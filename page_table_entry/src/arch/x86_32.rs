//! 32-bit x86 page-table entries, with or without PAE.

use core::fmt;

use chaludos_address::{AddressError, PhysicalAddress};

use crate::{GenericPTE, MappingFlags};

const PRESENT: u32 = 1 << 0;
const WRITABLE: u32 = 1 << 1;
const USER: u32 = 1 << 2;
const WRITE_THROUGH: u32 = 1 << 3;
const CACHE_DISABLE: u32 = 1 << 4;
const HUGE_PAGE: u32 = 1 << 7;

const PAE_PRESENT: u64 = 1 << 0;
const PAE_WRITABLE: u64 = 1 << 1;
const PAE_USER: u64 = 1 << 2;
const PAE_WRITE_THROUGH: u64 = 1 << 3;
const PAE_CACHE_DISABLE: u64 = 1 << 4;
const PAE_HUGE_PAGE: u64 = 1 << 7;
const PAE_NO_EXECUTE: u64 = 1 << 63;

/// A 32-bit x86 entry used when PAE is disabled.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct X86NonPAEPTE(u32);

impl X86NonPAEPTE {
    const ADDRESS_MASK: u32 = 0xffff_f000;
    const HUGE_ADDRESS_MASK: u32 = 0xffc0_0000;

    pub const fn empty() -> Self {
        Self(0)
    }

    fn mapping_bits(flags: MappingFlags) -> u32 {
        if flags.is_empty() {
            return 0;
        }
        let mut bits = PRESENT;
        if flags.contains(MappingFlags::WRITE) {
            bits |= WRITABLE;
        }
        if flags.contains(MappingFlags::USER) {
            bits |= USER;
        }
        if flags.intersects(MappingFlags::DEVICE | MappingFlags::UNCACHED) {
            bits |= WRITE_THROUGH | CACHE_DISABLE;
        }
        bits
    }
}

impl GenericPTE for X86NonPAEPTE {
    type RawBits = u32;

    fn new_page(
        paddr: PhysicalAddress,
        flags: MappingFlags,
        is_huge: bool,
    ) -> Result<Self, AddressError> {
        let paddr = u32::try_from(paddr)?;
        let address_mask = if is_huge {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        let mut bits = Self::mapping_bits(flags);
        if is_huge {
            bits |= HUGE_PAGE;
        }
        Ok(Self(bits | (paddr & address_mask)))
    }

    fn new_table(paddr: PhysicalAddress) -> Result<Self, AddressError> {
        let paddr = u32::try_from(paddr)?;
        Ok(Self(
            PRESENT | WRITABLE | USER | (paddr & Self::ADDRESS_MASK),
        ))
    }

    fn paddr(&self) -> Result<PhysicalAddress, AddressError> {
        let address_mask = if self.is_huge() {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        PhysicalAddress::try_from(self.0 & address_mask)
    }

    fn flags(&self) -> MappingFlags {
        if self.0 & PRESENT == 0 {
            return MappingFlags::empty();
        }
        let mut flags = MappingFlags::READ | MappingFlags::EXECUTE;
        if self.0 & WRITABLE != 0 {
            flags |= MappingFlags::WRITE;
        }
        if self.0 & USER != 0 {
            flags |= MappingFlags::USER;
        }
        if self.0 & CACHE_DISABLE != 0 {
            flags |= MappingFlags::UNCACHED;
        }
        flags
    }

    fn set_paddr(&mut self, paddr: PhysicalAddress) -> Result<(), AddressError> {
        let paddr = u32::try_from(paddr)?;
        let address_mask = if self.is_huge() {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        self.0 = (self.0 & !address_mask) | (paddr & address_mask);
        Ok(())
    }

    fn set_flags(&mut self, flags: MappingFlags, is_huge: bool) -> Result<(), AddressError> {
        let address_mask = if is_huge {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        self.0 = (self.0 & address_mask) | Self::mapping_bits(flags);
        if is_huge {
            self.0 |= HUGE_PAGE;
        }
        Ok(())
    }

    fn bits(self) -> Self::RawBits {
        self.0
    }

    fn is_unused(&self) -> bool {
        self.0 == 0
    }

    fn is_present(&self) -> bool {
        self.0 & PRESENT != 0
    }

    fn is_huge(&self) -> bool {
        self.0 & HUGE_PAGE != 0
    }

    fn clear(&mut self) {
        self.0 = 0;
    }
}

impl fmt::Debug for X86NonPAEPTE {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("X86NonPAEPTE")
            .field("raw", &self.0)
            .field("paddr", &self.paddr())
            .field("flags", &self.flags())
            .finish()
    }
}

/// A 64-bit x86 page-table entry used by 32-bit PAE paging.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct X86PAEPTE(u64);

impl X86PAEPTE {
    const ADDRESS_MASK: u64 = 0x0000_000f_ffff_f000;
    const HUGE_ADDRESS_MASK: u64 = 0x0000_000f_ffe0_0000;

    pub const fn empty() -> Self {
        Self(0)
    }

    fn mapping_bits(flags: MappingFlags) -> u64 {
        if flags.is_empty() {
            return 0;
        }
        let mut bits = PAE_PRESENT;
        if flags.contains(MappingFlags::WRITE) {
            bits |= PAE_WRITABLE;
        }
        if flags.contains(MappingFlags::USER) {
            bits |= PAE_USER;
        }
        if flags.intersects(MappingFlags::DEVICE | MappingFlags::UNCACHED) {
            bits |= PAE_WRITE_THROUGH | PAE_CACHE_DISABLE;
        }
        if !flags.contains(MappingFlags::EXECUTE) {
            bits |= PAE_NO_EXECUTE;
        }
        bits
    }
}

impl GenericPTE for X86PAEPTE {
    type RawBits = u64;

    fn new_page(
        paddr: PhysicalAddress,
        flags: MappingFlags,
        is_huge: bool,
    ) -> Result<Self, AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::ADDRESS_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let address_mask = if is_huge {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        let mut bits = Self::mapping_bits(flags);
        if is_huge {
            bits |= PAE_HUGE_PAGE;
        }
        Ok(Self(bits | (paddr & address_mask)))
    }

    fn new_table(paddr: PhysicalAddress) -> Result<Self, AddressError> {
        Self::new_table_at_level(paddr, usize::MAX)
    }

    fn new_table_at_level(
        paddr: PhysicalAddress,
        parent_level: usize,
    ) -> Result<Self, AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::ADDRESS_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let mut flags = PAE_PRESENT;
        if parent_level != 0 {
            flags |= PAE_WRITABLE | PAE_USER;
        }
        Ok(Self(flags | (paddr & Self::ADDRESS_MASK)))
    }

    fn paddr(&self) -> Result<PhysicalAddress, AddressError> {
        let address_mask = if self.is_huge() {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        PhysicalAddress::try_from(self.0 & address_mask)
    }

    fn flags(&self) -> MappingFlags {
        if self.0 & PAE_PRESENT == 0 {
            return MappingFlags::empty();
        }
        let mut flags = MappingFlags::READ;
        if self.0 & PAE_WRITABLE != 0 {
            flags |= MappingFlags::WRITE;
        }
        if self.0 & PAE_NO_EXECUTE == 0 {
            flags |= MappingFlags::EXECUTE;
        }
        if self.0 & PAE_USER != 0 {
            flags |= MappingFlags::USER;
        }
        if self.0 & PAE_CACHE_DISABLE != 0 {
            flags |= MappingFlags::UNCACHED;
        }
        flags
    }

    fn set_paddr(&mut self, paddr: PhysicalAddress) -> Result<(), AddressError> {
        let paddr = u64::try_from(paddr)?;
        if paddr & !(Self::ADDRESS_MASK | 0xfff) != 0 {
            return Err(AddressError::ExceedsPhysicalAddressWidth);
        }
        let address_mask = if self.is_huge() {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        self.0 = (self.0 & !address_mask) | (paddr & address_mask);
        Ok(())
    }

    fn set_flags(&mut self, flags: MappingFlags, is_huge: bool) -> Result<(), AddressError> {
        let address_mask = if is_huge {
            Self::HUGE_ADDRESS_MASK
        } else {
            Self::ADDRESS_MASK
        };
        self.0 = (self.0 & address_mask) | Self::mapping_bits(flags);
        if is_huge {
            self.0 |= PAE_HUGE_PAGE;
        }
        Ok(())
    }

    fn bits(self) -> Self::RawBits {
        self.0
    }

    fn is_unused(&self) -> bool {
        self.0 == 0
    }

    fn is_present(&self) -> bool {
        self.0 & PAE_PRESENT != 0
    }

    fn is_huge(&self) -> bool {
        self.0 & PAE_HUGE_PAGE != 0
    }

    fn clear(&mut self) {
        self.0 = 0;
    }
}

impl fmt::Debug for X86PAEPTE {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("X86PAEPTE")
            .field("raw", &self.0)
            .field("paddr", &self.paddr())
            .field("flags", &self.flags())
            .finish()
    }
}

cfg_select! {
    feature = "pae" => {
        pub type X86PTE = X86PAEPTE;
    }
    _ => {
        pub type X86PTE = X86NonPAEPTE;
    }
}
