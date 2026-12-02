#![cfg_attr(not(test), no_std)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc = include_str!("../README.md")]

mod arch;
mod page_table;

use core::fmt::Debug;

use arrayvec::ArrayVec;
use chaludos_address::{
    AddressError, PageSize, PhysicalAddress, VirtualAddress, VirtualAddressValue,
};
#[doc(no_inline)]
pub use page_table_entry::{GenericPTE, MappingFlags};

pub use self::arch::*;
pub use self::page_table::{
    PageTable, PageTable32, PageTable32Cursor, PageTable64, PageTable64Cursor, PageTableCursor,
    PageTableOwner, PageTableView, PageTableViewMut,
};

/// The error type for page table operation failures.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum PagingError {
    /// Cannot allocate memory.
    NoMemory,
    /// The address is not aligned to the page size.
    NotAligned,
    /// The mapping is not present.
    NotMapped,
    /// The mapping is already present.
    AlreadyMapped,
    /// The virtual address is not canonical for this paging mode.
    InvalidVirtualAddress,
    /// The page table entry represents a huge page, but the target physical
    /// frame is 4K in size.
    MappedToHugePage,
    /// The page size is not supported by this page-table configuration.
    UnsupportedPageSize,
    /// The paging metadata specifies an unsupported number of levels.
    UnsupportedLevelCount,
    /// An address could not be represented or encoded by the selected backend.
    Address(AddressError),
}

#[cfg(feature = "axerrno")]
impl From<PagingError> for axerrno::AxError {
    fn from(value: PagingError) -> Self {
        match value {
            PagingError::NoMemory => axerrno::AxError::NoMemory,
            _ => axerrno::AxError::InvalidInput,
        }
    }
}

/// The specialized `Result` type for page table operations.
pub type PagingResult<T = ()> = Result<T, PagingError>;

impl From<AddressError> for PagingError {
    fn from(value: AddressError) -> Self {
        Self::Address(value)
    }
}

/// The **architecture-dependent** metadata that must be provided for
/// [`PageTableOwner`].
pub trait PagingMetaData: PagingTlb {
    /// The number of levels of the hardware page table.
    const LEVELS: usize;
    /// The maximum number of bits of physical address.
    const PA_MAX_BITS: usize;
    /// The maximum number of bits of virtual address.
    const VA_MAX_BITS: usize;

    /// The bit shift used to select an entry at `level`, starting at level 0
    /// for the root table.
    fn level_shift(level: usize) -> usize {
        if level >= Self::LEVELS {
            usize::MAX
        } else {
            12 + (Self::LEVELS - 1 - level) * 9
        }
    }

    /// The number of valid entries in a table at `level`.
    fn table_entries(level: usize) -> usize {
        let _ = level;
        512
    }

    /// The page size mapped by a leaf entry at `level`.
    fn page_size(level: usize) -> Option<PageSize> {
        match Self::level_shift(level) {
            12 => Some(PageSize::Size4K),
            20 => Some(PageSize::Size1M),
            21 => Some(PageSize::Size2M),
            22 => Some(PageSize::Size4M),
            28 => Some(PageSize::Size256M),
            30 => Some(PageSize::Size1G),
            39 => Some(PageSize::Size512G),
            _ => None,
        }
    }

    /// The required physical alignment of a table at `level`.
    fn table_alignment(level: usize) -> usize {
        let _ = level;
        PageSize::BASE.value()
    }

    /// Canonicalizes a virtual address produced while walking a table.
    fn canonicalize_vaddr(vaddr: usize) -> usize {
        let bits = Self::VA_MAX_BITS;
        if bits == 0 || bits >= usize::BITS as usize {
            return vaddr;
        }
        let mask = (1usize << bits) - 1;
        let sign_bit = 1usize << (bits - 1);
        let address = vaddr & mask;
        if address & sign_bit == 0 {
            address
        } else {
            address | !mask
        }
    }

    /// Whether a given physical address is valid.
    #[inline]
    fn paddr_is_valid(paddr: PhysicalAddress) -> bool {
        paddr.fits_bits(Self::PA_MAX_BITS)
    }

    /// Whether a physical address is valid for this paging mode's root table.
    fn root_paddr_is_valid(paddr: PhysicalAddress) -> bool {
        Self::paddr_is_valid(paddr)
    }

    /// Whether a given virtual address is valid.
    #[inline]
    fn vaddr_is_valid(vaddr: usize) -> bool {
        if Self::VA_MAX_BITS == 0 {
            return false;
        }
        if Self::VA_MAX_BITS >= usize::BITS as usize {
            return true;
        }
        // default: top bits sign extended
        let top_mask = usize::MAX << (Self::VA_MAX_BITS - 1);
        (vaddr & top_mask) == 0 || (vaddr & top_mask) == top_mask
    }
}

/// Local TLB operations associated with a page-table address type.
///
/// Remote invalidation and shootdown coordination are owned by the kernel's
/// address-space management layer.
pub trait PagingTlb: Sync + Send {
    /// The virtual address to be translated in this page table.
    type VirtAddr: VirtualAddressValue;

    /// Invalidate a single virtual address, or the full local TLB when `None`.
    fn flush_tlb(vaddr: Option<Self::VirtAddr>);
}

/// Allocates and accesses physical memory used to store page tables.
///
/// The allocator is supplied by the caller and is borrowed by the owner and
/// views; it is not owned by either page-table type.
///
/// # Safety
///
/// Implementors must ensure that allocated frames remain physically contiguous
/// and that `phys_to_virt` returns a valid, suitably aligned, contiguous
/// mapping covering every allocated frame until it is deallocated. The mapping
/// must not be used through conflicting references while the page-table
/// implementation accesses it. Deallocation must only release frames
/// previously returned by this allocator.
pub unsafe trait PagingAllocator {
    /// Allocate `num` contiguous 4K frames aligned to `align` bytes.
    ///
    /// The allocation must be zeroable through the returned virtual mapping.
    fn alloc_frames(&self, num: usize, align: usize) -> Option<PhysicalAddress>;
    /// Free `num` contiguous 4K frames starting at `paddr`.
    fn dealloc_frames(&self, paddr: PhysicalAddress, num: usize);
    /// Return a virtual address that maps the given physical address.
    ///
    /// The allocator's safety contract applies to the complete allocation
    /// containing this address, not just to the first byte.
    fn phys_to_virt(&self, paddr: PhysicalAddress) -> VirtualAddress;

    /// Allocate one 4K frame.
    fn alloc_frame(&self) -> Option<PhysicalAddress> {
        self.alloc_frames(1, PageSize::BASE.value())
    }

    /// Free one 4K frame.
    fn dealloc_frame(&self, paddr: PhysicalAddress) {
        self.dealloc_frames(paddr, 1)
    }
}

pub use PagingAllocator as PagingHandler;




// TODO: tune threshold; employ a more advanced data structure
const SMALL_FLUSH_THRESHOLD: usize = 32;

enum TlbFlusher<M: PagingMetaData> {
    None,
    Array(ArrayVec<M::VirtAddr, SMALL_FLUSH_THRESHOLD>),
    Full,
}
