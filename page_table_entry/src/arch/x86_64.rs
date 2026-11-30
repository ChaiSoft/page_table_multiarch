//! x86 page table entries on 64-bit paging.

use core::fmt;

use chaludos_address::{AddressError, PhysicalAddress};
pub use x86_64::structures::paging::page_table::PageTableFlags as PTF;

use crate::{GenericPTE, MappingFlags};

impl From<PTF> for MappingFlags {
    fn from(f: PTF) -> Self {
        if !f.contains(PTF::PRESENT) {
            return Self::empty();
        }
        let mut ret = Self::READ;
        if f.contains(PTF::WRITABLE) {
            ret |= Self::WRITE;
        }
        if !f.contains(PTF::NO_EXECUTE) {
            ret |= Self::EXECUTE;
        }
        if f.contains(PTF::USER_ACCESSIBLE) {
            ret |= Self::USER;
        }
        if f.contains(PTF::NO_CACHE) {
            ret |= Self::UNCACHED;
        }
        ret
    }
}

impl From<MappingFlags> for PTF {
    fn from(f: MappingFlags) -> Self {
        if f.is_empty() {
            return Self::empty();
        }
        let mut ret = Self::PRESENT;
        if f.contains(MappingFlags::WRITE) {
            ret |= Self::WRITABLE;
        }
        if !f.contains(MappingFlags::EXECUTE) {
            ret |= Self::NO_EXECUTE;
        }
        if f.contains(MappingFlags::USER) {
            ret |= Self::USER_ACCESSIBLE;
        }
        if f.contains(MappingFlags::DEVICE) || f.contains(MappingFlags::UNCACHED) {
            ret |= Self::NO_CACHE | Self::WRITE_THROUGH;
        }
        ret
    }
}

/// An x86_64 page table entry.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct X64PTE(u64);

impl X64PTE {
    // bits 12..52
    const PHYS_ADDR_MASK: u64 = 0x000f_ffff_ffff_f000;

    /// Creates an empty descriptor with all bits set to zero.
    pub const fn empty() -> Self {
        Self(0)
    }
}

impl GenericPTE for X64PTE {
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
        let mut flags = PTF::from(flags);
        if is_huge {
            flags |= PTF::HUGE_PAGE;
        }
        Ok(Self(flags.bits() as u64 | (paddr & Self::PHYS_ADDR_MASK)))
    }

    fn new_table(paddr: PhysicalAddress) -> Result<Self, AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::PHYS_ADDR_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let flags = PTF::PRESENT | PTF::WRITABLE | PTF::USER_ACCESSIBLE;
        Ok(Self(flags.bits() | (paddr & Self::PHYS_ADDR_MASK)))
    }

    fn paddr(&self) -> Result<PhysicalAddress, AddressError> {
        PhysicalAddress::try_from(self.0 & Self::PHYS_ADDR_MASK)
    }

    fn flags(&self) -> MappingFlags {
        PTF::from_bits_truncate(self.0).into()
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
        let mut flags = PTF::from(flags);
        if is_huge {
            flags |= PTF::HUGE_PAGE;
        }
        self.0 = (self.0 & Self::PHYS_ADDR_MASK) | flags.bits();
        Ok(())
    }

    fn bits(self) -> Self::RawBits {
        self.0
    }

    fn is_unused(&self) -> bool {
        self.0 == 0
    }

    fn is_present(&self) -> bool {
        PTF::from_bits_truncate(self.0).contains(PTF::PRESENT)
    }

    fn is_huge(&self) -> bool {
        PTF::from_bits_truncate(self.0).contains(PTF::HUGE_PAGE)
    }

    fn clear(&mut self) {
        self.0 = 0
    }
}

impl fmt::Debug for X64PTE {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut f = f.debug_struct("X64PTE");
        f.field("raw", &self.0)
            .field("paddr", &self.paddr())
            .field("flags", &self.flags())
            .finish()
    }
}
