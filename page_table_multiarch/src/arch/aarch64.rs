//! AArch64 specific page table structures.

use core::arch::asm;

use chaludos_address::{VirtualAddress, VirtualAddressValue};
use page_table_entry::aarch64::{A64D128PTE, A64PTE};

use crate::{
    PageSize, PageTable, PageTableCursor, PageTableView,
    PageTableViewMut, PagingMetaData, PagingTlb,
};

/// Metadata of AArch64 page tables.
pub struct A64PagingMetaData;

impl PagingMetaData for A64PagingMetaData {
    const LEVELS: usize = 4;
    const PA_MAX_BITS: usize = 48;
    const VA_MAX_BITS: usize = 48;

    fn vaddr_is_valid(vaddr: usize) -> bool {
        let top_bits = vaddr >> Self::VA_MAX_BITS;
        top_bits == 0 || top_bits == 0xffff
    }
}

impl PagingTlb for A64PagingMetaData {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(vaddr: Option<Self::VirtAddr>) {
        unsafe {
            if let Some(vaddr) = vaddr {
                // TLB Invalidate by VA, All ASID, EL1, Inner Shareable
                const VA_MASK: usize = (1 << 44) - 1; // VA[55:12] => bits[43:0]
                asm!("tlbi vaae1is, {}; dsb sy; isb", in(reg) ((vaddr.as_usize() >> 12) & VA_MASK))
            } else {
                // TLB Invalidate by VMID, All at stage 1, EL1
                asm!("tlbi vmalle1; dsb sy; isb")
            }
        }
    }
}

/// Metadata for VMSAv9-128 with a 4 KiB granule, 48-bit VA, and 56-bit PA.
pub struct A64D128PagingMetaData;

impl PagingMetaData for A64D128PagingMetaData {
    const LEVELS: usize = 5;
    const PA_MAX_BITS: usize = 56;
    const VA_MAX_BITS: usize = 48;

    fn level_shift(level: usize) -> usize {
        match level {
            0 => 44,
            1 => 36,
            2 => 28,
            3 => 20,
            4 => 12,
            _ => usize::MAX,
        }
    }

    fn table_entries(level: usize) -> usize {
        match level {
            0 => 16,
            1..=4 => 256,
            _ => 0,
        }
    }

    fn page_size(level: usize) -> Option<PageSize> {
        match level {
            2 => Some(PageSize::Size256M),
            3 => Some(PageSize::Size1M),
            4 => Some(PageSize::Size4K),
            _ => None,
        }
    }
}

impl PagingTlb for A64D128PagingMetaData {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(vaddr: Option<Self::VirtAddr>) {
        unsafe {
            if let Some(vaddr) = vaddr {
                const VA_MASK: usize = (1 << 44) - 1;
                asm!("tlbi vaae1is, {}; dsb sy; isb", in(reg) ((vaddr.as_usize() >> 12) & VA_MASK))
            } else {
                asm!("tlbi vmalle1; dsb sy; isb")
            }
        }
    }
}

/// AArch64 VMSAv8-64 translation table.
pub type A64PageTable<'a, H> = PageTable<'a, A64PagingMetaData, A64PTE, H>;
/// AArch64 VMSAv8-64 non-owning view
pub type A64PageTableView<'a, H> = PageTableView<'a, A64PagingMetaData, A64PTE, H>;
/// AArch64 VMSAv8-64 mutable non-owning view
pub type A64PageTableViewMut<'a, H> = PageTableViewMut<'a, A64PagingMetaData, A64PTE, H>;
/// AArch64 VMSAv8-64 translation table cursor.
pub type A64PageTableCursor<'b, 'a, H> = PageTableCursor<'b, 'a, A64PagingMetaData, A64PTE, H>;

/// AArch64 VMSAv9-128 translation table using a 4 KiB granule.
pub type A64D128PageTable<'a, H> =
    PageTable<'a, A64D128PagingMetaData, A64D128PTE, H>;
/// AArch64 VMSAv9-128 non-owning view using a 4 KiB granule.
pub type A64D128PageTableView<'a, H> = PageTableView<'a, A64D128PagingMetaData, A64D128PTE, H>;
/// AArch64 VMSAv9-128 mutable non-owning view using a 4 KiB granule.
pub type A64D128PageTableViewMut<'a, H> = PageTableViewMut<'a, A64D128PagingMetaData, A64D128PTE, H>;

/// Cursor for [`A64D128PageTable`].
pub type A64D128PageTableCursor<'b, 'a, H> =
    PageTableCursor<'b, 'a, A64D128PagingMetaData, A64D128PTE, H>;
