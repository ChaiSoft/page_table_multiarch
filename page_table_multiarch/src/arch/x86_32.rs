//! 32-bit x86 paging metadata and aliases.

use chaludos_address::VirtualAddress;
use page_table_entry::x86_32::{X86NonPAEPTE, X86PAEPTE, X86PTE};

use crate::{PageSize, PageTable, PageTableCursor, PagingMetaData, PagingTlb};

/// Metadata for 32-bit x86 two-level paging without PAE.
pub struct X86NonPAEPagingMetaData;

impl PagingMetaData for X86NonPAEPagingMetaData {
    const LEVELS: usize = 2;
    const PA_MAX_BITS: usize = 32;
    const VA_MAX_BITS: usize = 32;

    fn level_shift(level: usize) -> usize {
        match level {
            0 => 22,
            1 => 12,
            _ => usize::MAX,
        }
    }

    fn table_entries(level: usize) -> usize {
        match level {
            0 | 1 => 1024,
            _ => 0,
        }
    }

    fn page_size(level: usize) -> Option<PageSize> {
        match level {
            0 => Some(PageSize::Size4M),
            1 => Some(PageSize::Size4K),
            _ => None,
        }
    }

    fn vaddr_is_valid(vaddr: usize) -> bool {
        vaddr <= u32::MAX as usize
    }

    fn canonicalize_vaddr(vaddr: usize) -> usize {
        vaddr & u32::MAX as usize
    }
}

impl PagingTlb for X86NonPAEPagingMetaData {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(vaddr: Option<Self::VirtAddr>) {
        unsafe {
            if let Some(vaddr) = vaddr {
                x86::tlb::flush(vaddr.into());
            } else {
                x86::tlb::flush_all();
            }
        }
    }
}

/// Metadata for 32-bit x86 three-level PAE paging.
pub struct X86PAEPagingMetaData;

impl PagingMetaData for X86PAEPagingMetaData {
    const LEVELS: usize = 3;
    const PA_MAX_BITS: usize = 36;
    const VA_MAX_BITS: usize = 32;

    fn level_shift(level: usize) -> usize {
        match level {
            0 => 30,
            1 => 21,
            2 => 12,
            _ => usize::MAX,
        }
    }

    fn table_entries(level: usize) -> usize {
        match level {
            0 => 4,
            1 | 2 => 512,
            _ => 0,
        }
    }

    fn page_size(level: usize) -> Option<PageSize> {
        match level {
            1 => Some(PageSize::Size2M),
            2 => Some(PageSize::Size4K),
            _ => None,
        }
    }

    fn vaddr_is_valid(vaddr: usize) -> bool {
        vaddr <= u32::MAX as usize
    }

    fn canonicalize_vaddr(vaddr: usize) -> usize {
        vaddr & u32::MAX as usize
    }

    fn root_paddr_is_valid(paddr: chaludos_address::PhysicalAddress) -> bool {
        paddr.fits_bits(32)
    }
}

impl PagingTlb for X86PAEPagingMetaData {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(vaddr: Option<Self::VirtAddr>) {
        unsafe {
            if let Some(vaddr) = vaddr {
                x86::tlb::flush(vaddr.into());
            } else {
                x86::tlb::flush_all();
            }
        }
    }
}

cfg_select! {
    feature = "pae" => {
        /// Metadata selected by the `pae` compile-time feature.
        pub type X86PagingMetaData = X86PAEPagingMetaData;
    }
    _ => {
        /// Metadata selected by the `pae` compile-time feature.
        pub type X86PagingMetaData = X86NonPAEPagingMetaData;
    }
}

/// The selected 32-bit x86 page table; enable `pae` for PAE.
pub type X86PageTable<'a, A> = PageTable<'a, X86PagingMetaData, X86PTE, A>;
/// Cursor for [`X86PageTable`].
pub type X86PageTableCursor<'b, 'a, A> = PageTableCursor<'b, 'a, X86PagingMetaData, X86PTE, A>;
/// Explicit non-PAE page table.
pub type X86NonPAEPageTable<'a, A> = PageTable<'a, X86NonPAEPagingMetaData, X86NonPAEPTE, A>;
/// Explicit PAE page table.
pub type X86PAEPageTable<'a, A> = PageTable<'a, X86PAEPagingMetaData, X86PAEPTE, A>;
