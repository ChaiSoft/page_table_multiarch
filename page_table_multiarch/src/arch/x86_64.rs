//! x86 specific page table structures.

use chaludos_address::VirtualAddress;
use page_table_entry::x86_64::X64PTE;

use crate::{PageTable, PageTableCursor, PageTableView, PageTableViewMut, PagingMetaData, PagingTlb};

/// metadata of x86_64 page tables.
pub struct X64PagingMetaData<const LEVELS: usize = 4>;

impl<const LEVELS: usize> PagingMetaData for X64PagingMetaData<LEVELS> {
    const LEVELS: usize = LEVELS;
    const PA_MAX_BITS: usize = 52;
    const VA_MAX_BITS: usize = if LEVELS == 5 { 57 } else { 48 };
}

impl<const LEVELS: usize> PagingTlb for X64PagingMetaData<LEVELS> {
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

/// x86_64 page table.
pub type X64PageTable<'a, H> = PageTable<'a, X64PagingMetaData<4>, X64PTE, H>;
/// x86_64 page table view.
pub type X64PageTableView<'a, H> = PageTableView<'a, X64PagingMetaData<4>, X64PTE, H>;
/// x86_64 page table view mutable.
pub type X64PageTableViewMut<'a, H> = PageTableViewMut<'a, X64PagingMetaData<4>, X64PTE, H>;
/// x86_64 page table cursor.
pub type X64PageTableCursor<'b, 'a, H> = PageTableCursor<'b, 'a, X64PagingMetaData<4>, X64PTE, H>;

/// x86_64 five-level page table.
pub type X64PageTable5<'a, H> = PageTable<'a, X64PagingMetaData<5>, X64PTE, H>;
/// x86_64 five-level page table view.
pub type X64PageTable5View<'a, H> = PageTableView<'a, X64PagingMetaData<5>, X64PTE, H>;
/// x86_64 five-level page table view mutable.
pub type X64PageTable5ViewMut<'a, H> = PageTableViewMut<'a, X64PagingMetaData<5>, X64PTE, H>;
/// x86_64 five-level page table cursor.
pub type X64PageTable5Cursor<'b, 'a, H> =
    PageTableCursor<'b, 'a, X64PagingMetaData<5>, X64PTE, H>;
