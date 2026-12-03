//! AArch64 VMSAv8-64 translation table format descriptors.

use core::fmt;

use aarch64_cpu::registers::MAIR_EL1;
use chaludos_address::{AddressError, PhysicalAddress};

use crate::{GenericPTE, MappingFlags};

bitflags::bitflags! {
    /// Memory attribute fields in the VMSAv8-64 translation table format descriptors.
    #[derive(Debug)]
    pub struct DescriptorAttr: u64 {
        // Attribute fields in stage 1 VMSAv8-64 Block and Page descriptors:

        /// Whether the descriptor is valid.
        const VALID =       1 << 0;
        /// The descriptor gives the address of the next level of translation table or 4KB page.
        /// (not a 2M, 1G block)
        const NON_BLOCK =   1 << 1;
        /// Memory attributes index field.
        const ATTR_INDX =   0b111 << 2;
        /// Non-secure bit. For memory accesses from Secure state, specifies whether the output
        /// address is in Secure or Non-secure memory.
        const NS =          1 << 5;
        /// Access permission: accessable at EL0.
        const AP_EL0 =      1 << 6;
        /// Access permission: read-only.
        const AP_RO =       1 << 7;
        /// Shareability: Inner Shareable (otherwise Outer Shareable).
        const INNER =       1 << 8;
        /// Shareability: Inner or Outer Shareable (otherwise Non-shareable).
        const SHAREABLE =   1 << 9;
        /// The Access flag.
        const AF =          1 << 10;
        /// The not global bit.
        const NG =          1 << 11;
        /// Indicates that 16 adjacent translation table entries point to contiguous memory regions.
        const CONTIGUOUS =  1 <<  52;
        /// The Privileged execute-never field.
        const PXN =         1 <<  53;
        /// The Execute-never or Unprivileged execute-never field.
        const UXN =         1 <<  54;

        // Next-level attributes in stage 1 VMSAv8-64 Table descriptors:

        /// PXN limit for subsequent levels of lookup.
        const PXN_TABLE =           1 << 59;
        /// XN limit for subsequent levels of lookup.
        const XN_TABLE =            1 << 60;
        /// Access permissions limit for subsequent levels of lookup: access at EL0 not permitted.
        const AP_NO_EL0_TABLE =     1 << 61;
        /// Access permissions limit for subsequent levels of lookup: write access not permitted.
        const AP_NO_WRITE_TABLE =   1 << 62;
        /// For memory accesses from Secure state, specifies the Security state for subsequent
        /// levels of lookup.
        const NS_TABLE =            1 << 63;
    }
}

/// The memory attributes index field in the descriptor, which is used to index
/// into the MAIR (Memory Attribute Indirection Register).
#[repr(u64)]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum MemAttr {
    /// Device-nGnRE memory
    Device = 0,
    /// Normal memory
    Normal = 1,
    /// Normal non-cacheable memory
    NormalNonCacheable = 2,
}

impl DescriptorAttr {
    #[allow(clippy::unusual_byte_groupings)]
    const ATTR_INDEX_MASK: u64 = 0b111_00;

    /// Constructs a descriptor from the memory index, leaving the other fields
    /// empty.
    pub const fn from_mem_attr(idx: MemAttr) -> Self {
        let mut bits = (idx as u64) << 2;
        if matches!(idx, MemAttr::Normal | MemAttr::NormalNonCacheable) {
            bits |= Self::INNER.bits() | Self::SHAREABLE.bits();
        }
        Self::from_bits_retain(bits)
    }

    /// Returns the memory attribute index field.
    pub const fn mem_attr(&self) -> Option<MemAttr> {
        let idx = (self.bits() & Self::ATTR_INDEX_MASK) >> 2;
        Some(match idx {
            0 => MemAttr::Device,
            1 => MemAttr::Normal,
            2 => MemAttr::NormalNonCacheable,
            _ => return None,
        })
    }
}

impl MemAttr {
    /// The MAIR_ELx register should be set to this value to match the memory
    /// attributes in the descriptors.
    pub const MAIR_VALUE: u64 = {
        // Device-nGnRE memory
        let attr0 = MAIR_EL1::Attr0_Device::nonGathering_nonReordering_EarlyWriteAck.value;
        // Normal memory
        let attr1 = MAIR_EL1::Attr1_Normal_Inner::WriteBack_NonTransient_ReadWriteAlloc.value
            | MAIR_EL1::Attr1_Normal_Outer::WriteBack_NonTransient_ReadWriteAlloc.value;
        let attr2 = MAIR_EL1::Attr2_Normal_Inner::NonCacheable.value
            + MAIR_EL1::Attr2_Normal_Outer::NonCacheable.value;
        attr0 | attr1 | attr2 // 0x44_ff_04
    };
}

impl From<DescriptorAttr> for MappingFlags {
    fn from(attr: DescriptorAttr) -> Self {
        if !attr.contains(DescriptorAttr::VALID) {
            return Self::empty();
        }
        let mut flags = Self::READ;
        if !attr.contains(DescriptorAttr::AP_RO) {
            flags |= Self::WRITE;
        }
        cfg_select! {
            feature = "arm-el2" => {
                if !attr.intersects(DescriptorAttr::UXN) {
                    flags |= Self::EXECUTE;
                }
            },
            _ => {
                if attr.contains(DescriptorAttr::AP_EL0) {
                    flags |= Self::USER;
                    if !attr.contains(DescriptorAttr::UXN) {
                        flags |= Self::EXECUTE;
                    }
                } else if !attr.intersects(DescriptorAttr::PXN) {
                    flags |= Self::EXECUTE;
                }
            },
        }
        match attr.mem_attr() {
            Some(MemAttr::Device) => flags |= Self::DEVICE,
            Some(MemAttr::NormalNonCacheable) => flags |= Self::UNCACHED,
            _ => {}
        }
        flags
    }
}

impl From<MappingFlags> for DescriptorAttr {
    fn from(flags: MappingFlags) -> Self {
        if flags.is_empty() {
            return Self::empty();
        }
        let mut attr = if flags.contains(MappingFlags::DEVICE) {
            Self::from_mem_attr(MemAttr::Device)
        } else if flags.contains(MappingFlags::UNCACHED) {
            Self::from_mem_attr(MemAttr::NormalNonCacheable)
        } else {
            Self::from_mem_attr(MemAttr::Normal)
        };
        if flags.contains(MappingFlags::READ) {
            attr |= Self::VALID;
        }
        if !flags.contains(MappingFlags::WRITE) {
            attr |= Self::AP_RO;
        }
        cfg_select! {
            feature = "arm-el2" => {            
                if !flags.contains(MappingFlags::EXECUTE) {
                    attr |= Self::UXN;
                }
            },
            _ =>  {
                if flags.contains(MappingFlags::USER) {
                    attr |= Self::AP_EL0 | Self::PXN;
                    if !flags.contains(MappingFlags::EXECUTE) {
                        attr |= Self::UXN;
                    }
                } else {
                    attr |= Self::UXN;
                    if !flags.contains(MappingFlags::EXECUTE) {
                        attr |= Self::PXN;
                    }
                }
            },
        }
        attr
    }
}

/// A VMSAv8-64 translation table descriptor.
///
/// Note that the **AttrIndx\[2:0\]** (bit\[4:2\]) field is set to `0` for
/// device memory, and `1` for normal memory. The system must configure the
/// MAIR_ELx system register accordingly.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct A64PTE(u64);

impl A64PTE {
    // bits 12..48
    const PHYS_ADDR_MASK: u64 = 0x0000_ffff_ffff_f000;

    /// Creates an empty descriptor with all bits set to zero.
    pub const fn empty() -> Self {
        Self(0)
    }
}

impl GenericPTE for A64PTE {
    type RawBits = u64;

    fn new_page(
        paddr: PhysicalAddress,
        flags: MappingFlags,
        is_huge: bool,
    ) -> Result<Self, AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let mut attr = DescriptorAttr::from(flags) | DescriptorAttr::AF;
        if !is_huge {
            attr |= DescriptorAttr::NON_BLOCK;
        }
        Ok(Self(attr.bits() | (paddr & Self::PHYS_ADDR_MASK)))
    }

    fn new_table(paddr: PhysicalAddress) -> Result<Self, AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let attr = DescriptorAttr::NON_BLOCK | DescriptorAttr::VALID;
        Ok(Self(attr.bits() | (paddr & Self::PHYS_ADDR_MASK)))
    }

    fn paddr(&self) -> Result<PhysicalAddress, AddressError> {
        PhysicalAddress::try_from(self.0 & Self::PHYS_ADDR_MASK)
    }

    fn flags(&self) -> MappingFlags {
        DescriptorAttr::from_bits_truncate(self.0).into()
    }

    fn set_paddr(&mut self, paddr: PhysicalAddress) -> Result<(), AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        self.0 = (self.0 & !Self::PHYS_ADDR_MASK) | (paddr & Self::PHYS_ADDR_MASK);
        Ok(())
    }

    fn set_flags(&mut self, flags: MappingFlags, is_huge: bool) -> Result<(), AddressError> {
        let mut attr = DescriptorAttr::from(flags) | DescriptorAttr::AF;
        if !is_huge {
            attr |= DescriptorAttr::NON_BLOCK;
        }
        self.0 = (self.0 & Self::PHYS_ADDR_MASK) | attr.bits();
        Ok(())
    }

    fn bits(self) -> Self::RawBits {
        self.0
    }

    fn is_unused(&self) -> bool {
        self.0 == 0
    }

    fn is_present(&self) -> bool {
        DescriptorAttr::from_bits_truncate(self.0).contains(DescriptorAttr::VALID)
    }

    fn is_huge(&self) -> bool {
        !DescriptorAttr::from_bits_truncate(self.0).contains(DescriptorAttr::NON_BLOCK)
    }

    fn clear(&mut self) {
        self.0 = 0
    }
}

impl fmt::Debug for A64PTE {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut f = f.debug_struct("A64PTE");
        f.field("raw", &self.0)
            .field("paddr", &self.paddr())
            .field("attr", &DescriptorAttr::from_bits_truncate(self.0))
            .field("flags", &self.flags())
            .finish()
    }
}

bitflags::bitflags! {
    /// VMSAv9-128 descriptor fields used by the generic page-table interface.
    #[derive(Debug, Clone, Copy)]
    pub struct D128DescriptorAttr: u128 {
        const VALID = 1 << 0;
        const ATTR_INDX = 0b111 << 2;
        const READ_ONLY = 1 << 7;
        const INNER = 1 << 8;
        const SHAREABLE = 1 << 9;
        const AF = 1 << 10;
        const NG = 1 << 11;
        const USER = 1 << 115;
        const WRITE = 1 << 116;
        const PXN = 1 << 117;
        const UXN = 1 << 118;
    }
}

/// A VMSAv9-128 translation table descriptor for a 4 KiB granule.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct A64D128PTE(u128);

impl A64D128PTE {
    const PHYS_ADDR_MASK: u128 = 0x00ff_ffff_ffff_f000;
    const SKL_MASK: u128 = 0b11 << 109;
    const SKL_SHIFT: usize = 109;

    /// Creates an empty descriptor with all bits set to zero.
    pub const fn empty() -> Self {
        Self(0)
    }

    fn mapping_bits(flags: MappingFlags) -> u128 {
        if flags.is_empty() {
            return 0;
        }
        let mut attr = D128DescriptorAttr::AF;
        if flags.contains(MappingFlags::READ) {
            attr |= D128DescriptorAttr::VALID;
        }
        if flags.contains(MappingFlags::WRITE) {
            attr |= D128DescriptorAttr::WRITE;
        } else {
            attr |= D128DescriptorAttr::READ_ONLY;
        }
        if flags.contains(MappingFlags::USER) {
            attr |= D128DescriptorAttr::USER | D128DescriptorAttr::PXN;
            if !flags.contains(MappingFlags::EXECUTE) {
                attr |= D128DescriptorAttr::UXN;
            }
        } else {
            attr |= D128DescriptorAttr::UXN;
            if !flags.contains(MappingFlags::EXECUTE) {
                attr |= D128DescriptorAttr::PXN;
            }
        }
        let memory_attribute = if flags.contains(MappingFlags::DEVICE) {
            MemAttr::Device
        } else if flags.contains(MappingFlags::UNCACHED) {
            MemAttr::NormalNonCacheable
        } else {
            MemAttr::Normal
        };
        let mut bits = attr.bits() | ((memory_attribute as u128) << 2);
        if matches!(
            memory_attribute,
            MemAttr::Normal | MemAttr::NormalNonCacheable
        ) {
            bits |= D128DescriptorAttr::INNER.bits() | D128DescriptorAttr::SHAREABLE.bits();
        }
        bits
    }

    fn address_mask(&self) -> u128 {
        let skl = (self.0 & Self::SKL_MASK) >> Self::SKL_SHIFT;
        let shift = match skl {
            1 => 20,
            2 => 28,
            3 => 36,
            _ => 12,
        };
        Self::PHYS_ADDR_MASK & !((1u128 << shift) - 1)
    }
}

impl GenericPTE for A64D128PTE {
    type RawBits = u128;

    unsafe fn load(ptr: *const Self) -> Self {
        let atomic = unsafe { portable_atomic::AtomicU128::from_ptr(ptr.cast_mut().cast()) };
        Self(atomic.load(portable_atomic::Ordering::Acquire))
    }

    unsafe fn store(ptr: *mut Self, value: Self) {
        let atomic = unsafe { portable_atomic::AtomicU128::from_ptr(ptr.cast::<u128>()) };
        atomic.store(value.0, portable_atomic::Ordering::Release);
    }

    fn new_page(
        paddr: PhysicalAddress,
        flags: MappingFlags,
        is_huge: bool,
    ) -> Result<Self, AddressError> {
        Self::new_page_at_level(paddr, flags, is_huge, if is_huge { 3 } else { 4 })
    }

    fn new_page_at_level(
        paddr: PhysicalAddress,
        flags: MappingFlags,
        is_huge: bool,
        level: usize,
    ) -> Result<Self, AddressError> {
        let paddr = u128::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let skl = if is_huge {
            match level {
                2 => 2,
                3 => 1,
                _ => return Err(AddressError::InvalidAlignment),
            }
        } else {
            if level != 4 {
                return Err(AddressError::InvalidAlignment);
            }
            0
        };
        let address_mask = Self::PHYS_ADDR_MASK & !((1u128 << (12 + (4 - level) * 8)) - 1);
        let descriptor =
            Self::mapping_bits(flags) | ((skl as u128) << Self::SKL_SHIFT) | (paddr & address_mask);
        Ok(Self(descriptor))
    }

    fn new_table(paddr: PhysicalAddress) -> Result<Self, AddressError> {
        Self::new_table_at_level(paddr, 0)
    }

    fn new_table_at_level(
        paddr: PhysicalAddress,
        _parent_level: usize,
    ) -> Result<Self, AddressError> {
        let paddr = u128::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        Ok(Self(
            (D128DescriptorAttr::VALID | D128DescriptorAttr::AF).bits()
                | (paddr & Self::PHYS_ADDR_MASK),
        ))
    }

    fn paddr(&self) -> Result<PhysicalAddress, AddressError> {
        PhysicalAddress::try_from(self.0 & self.address_mask())
    }

    fn flags(&self) -> MappingFlags {
        let attr = D128DescriptorAttr::from_bits_truncate(self.0);
        if !attr.contains(D128DescriptorAttr::VALID) {
            return MappingFlags::empty();
        }
        let mut flags = MappingFlags::READ;
        if attr.contains(D128DescriptorAttr::WRITE) && !attr.contains(D128DescriptorAttr::READ_ONLY)
        {
            flags |= MappingFlags::WRITE;
        }
        if attr.contains(D128DescriptorAttr::USER) {
            flags |= MappingFlags::USER;
            if !attr.contains(D128DescriptorAttr::UXN) {
                flags |= MappingFlags::EXECUTE;
            }
        } else if !attr.contains(D128DescriptorAttr::PXN) {
            flags |= MappingFlags::EXECUTE;
        }
        match (self.0 & D128DescriptorAttr::ATTR_INDX.bits()) >> 2 {
            value if value == MemAttr::Device as u128 => flags |= MappingFlags::DEVICE,
            value if value == MemAttr::NormalNonCacheable as u128 => {
                flags |= MappingFlags::UNCACHED;
            }
            _ => {}
        }
        flags
    }

    fn set_paddr(&mut self, paddr: PhysicalAddress) -> Result<(), AddressError> {
        let paddr = u128::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let address_mask = self.address_mask();
        self.0 = (self.0 & !address_mask) | (paddr & address_mask);
        Ok(())
    }

    fn set_flags(&mut self, flags: MappingFlags, _is_huge: bool) -> Result<(), AddressError> {
        let address_mask = self.address_mask();
        self.0 = (self.0 & (address_mask | Self::SKL_MASK)) | Self::mapping_bits(flags);
        Ok(())
    }

    fn bits(self) -> Self::RawBits {
        self.0
    }

    fn is_unused(&self) -> bool {
        self.0 == 0
    }

    fn is_present(&self) -> bool {
        self.0 & D128DescriptorAttr::VALID.bits() != 0
    }

    fn is_huge(&self) -> bool {
        self.0 & Self::SKL_MASK != 0
    }

    fn clear(&mut self) {
        self.0 = 0;
    }
}

impl fmt::Debug for A64D128PTE {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("A64D128PTE")
            .field("raw", &self.0)
            .field("paddr", &self.paddr())
            .field("attr", &D128DescriptorAttr::from_bits_truncate(self.0))
            .field("flags", &self.flags())
            .finish()
    }
}

#[cfg(test)]
mod d128_tests {
    use super::*;
    use chaludos_address::initialize_physical_address_bits;

    #[test]
    fn d128_descriptor_width_and_address_fields() {
        initialize_physical_address_bits(56).unwrap();
        assert_eq!(core::mem::size_of::<A64D128PTE>(), 16);

        let paddr = PhysicalAddress::try_from(0x00ab_cdef_1234_5000_u64).unwrap();
        let flags = MappingFlags::READ | MappingFlags::WRITE | MappingFlags::USER;
        let pte = A64D128PTE::new_page_at_level(paddr, flags, false, 4).unwrap();
        assert_eq!(pte.paddr().unwrap(), paddr);
        assert_eq!(pte.flags(), flags);
        assert_eq!((pte.bits() >> 109) & 3, 0);

        let pud = A64D128PTE::new_page_at_level(
            PhysicalAddress::try_from(0x1000_0000_u64).unwrap(),
            flags,
            true,
            2,
        )
        .unwrap();
        let pmd = A64D128PTE::new_page_at_level(
            PhysicalAddress::try_from(0x10_0000_u64).unwrap(),
            flags,
            true,
            3,
        )
        .unwrap();
        assert_eq!((pud.bits() >> 109) & 3, 2);
        assert_eq!((pmd.bits() >> 109) & 3, 1);
        assert_eq!(
            pud.paddr().unwrap(),
            PhysicalAddress::try_from(0x1000_0000_u64).unwrap()
        );
        assert_eq!(
            pmd.paddr().unwrap(),
            PhysicalAddress::try_from(0x10_0000_u64).unwrap()
        );
        let mut protected_pmd = pmd;
        protected_pmd
            .set_flags(MappingFlags::READ | MappingFlags::USER, true)
            .unwrap();
        assert_eq!((protected_pmd.bits() >> 109) & 3, 1);
        assert_eq!(protected_pmd.paddr().unwrap(), pmd.paddr().unwrap());
        assert_eq!(
            protected_pmd.flags(),
            MappingFlags::READ | MappingFlags::USER
        );
        assert!(PhysicalAddress::try_from(1_u64 << 56).is_err());
    }
}
