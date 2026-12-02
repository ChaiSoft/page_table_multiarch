//! ARMv7-A specific page table structures.

use core::arch::asm;

use chaludos_address::{PageSize, VirtualAddress, VirtualAddressValue};
use page_table_entry::arm::A32PTE;

use crate::{PageTable32, PageTable32Cursor, PagingMetaData, PagingTlb};

/// Metadata of ARMv7-A page tables.
pub struct A32PagingMetaData;

impl PagingMetaData for A32PagingMetaData {
    const LEVELS: usize = 2; // ARMv7-A uses 2-level page tables
    const PA_MAX_BITS: usize = 32;
    const VA_MAX_BITS: usize = 32;

    fn level_shift(level: usize) -> usize {
        match level {
            0 => 20,
            1 => 12,
            _ => usize::MAX,
        }
    }

    fn table_entries(level: usize) -> usize {
        match level {
            0 => 4096,
            1 => 256,
            _ => 0,
        }
    }

    fn page_size(level: usize) -> Option<crate::PageSize> {
        match level {
            0 => Some(crate::PageSize::Size1M),
            1 => Some(crate::PageSize::Size4K),
            _ => None,
        }
    }

    fn table_alignment(level: usize) -> usize {
        if level == 0 { 16 * 1024 } else { PageSize::SZ_4K.value() }
    }

    fn vaddr_is_valid(_vaddr: usize) -> bool {
        // All 32-bit addresses are valid
        //     vaddr < 0xFFFF_FFFF
        true
    }
}

impl PagingTlb for A32PagingMetaData {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(vaddr: Option<Self::VirtAddr>) {
        unsafe {
            if let Some(vaddr) = vaddr {
                // Invalidate unified TLB entry by MVA
                asm!(
                    "mcr p15, 0, {0}, c8, c7, 1", // TLBIMVA
                    in(reg) vaddr.as_usize(),
                );
            } else {
                // Invalidate entire unified TLB
                let zero: usize = 0;
                asm!(
                    "mcr p15, 0, {0}, c8, c7, 0", // TLBIALL
                    in(reg) zero,
                );
            }
            // Data Synchronization Barrier
            asm!("dsb");
            // Instruction Synchronization Barrier
            asm!("isb");
        }
    }
}

/// ARMv7-A Short-descriptor translation table.
pub type A32PageTable<'a, H> = PageTable32<'a, A32PagingMetaData, A32PTE, H>;
/// ARMv7-A translation table cursor.
pub type A32PageCursor<'b, 'a, H> = PageTable32Cursor<'b, 'a, A32PagingMetaData, A32PTE, H>;
