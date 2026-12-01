//! RISC-V specific page table structures.

use chaludos_address::{VirtualAddress, VirtualAddressValue};
use page_table_entry::riscv::Rv64PTE;

use crate::{
    PageTable, PageTableCursor, PageTableView, PageTableViewMut, PagingMetaData, PagingTlb,
};

/// A virtual address usable in RISC-V Sv39, Sv48, and Sv57 page tables.
pub trait SvVirtAddr: VirtualAddressValue {
    /// Flush the TLB.
    fn flush_tlb(vaddr: Option<Self>);
}

impl SvVirtAddr for VirtualAddress {
    #[inline]
    fn flush_tlb(vaddr: Option<Self>) {
        if let Some(vaddr) = vaddr {
            riscv::asm::sfence_vma(0, vaddr.as_usize())
        } else {
            riscv::asm::sfence_vma_all();
        }
    }
}

/// Metadata of RISC-V Sv39 page tables.
pub struct Sv39MetaData<VA: SvVirtAddr> {
    _virt_addr: core::marker::PhantomData<VA>,
}

/// Metadata of RISC-V Sv48 page tables.
pub struct Sv48MetaData<VA: SvVirtAddr> {
    _virt_addr: core::marker::PhantomData<VA>,
}

/// Metadata of RISC-V Sv57 page tables.
pub struct Sv57MetaData<VA: SvVirtAddr> {
    _virt_addr: core::marker::PhantomData<VA>,
}

impl<VA: SvVirtAddr> PagingMetaData for Sv39MetaData<VA> {
    const LEVELS: usize = 3;
    const PA_MAX_BITS: usize = 56;
    const VA_MAX_BITS: usize = 39;
}

impl<VA: SvVirtAddr> PagingTlb for Sv39MetaData<VA> {
    type VirtAddr = VA;

    fn flush_tlb(vaddr: Option<VA>) {
        <VA as SvVirtAddr>::flush_tlb(vaddr);
    }
}

impl<VA: SvVirtAddr> PagingMetaData for Sv48MetaData<VA> {
    const LEVELS: usize = 4;
    const PA_MAX_BITS: usize = 56;
    const VA_MAX_BITS: usize = 48;
}

impl<VA: SvVirtAddr> PagingTlb for Sv48MetaData<VA> {
    type VirtAddr = VA;

    fn flush_tlb(vaddr: Option<VA>) {
        <VA as SvVirtAddr>::flush_tlb(vaddr);
    }
}

impl<VA: SvVirtAddr> PagingMetaData for Sv57MetaData<VA> {
    const LEVELS: usize = 5;
    const PA_MAX_BITS: usize = 56;
    const VA_MAX_BITS: usize = 57;
}

impl<VA: SvVirtAddr> PagingTlb for Sv57MetaData<VA> {
    type VirtAddr = VA;

    fn flush_tlb(vaddr: Option<VA>) {
        <VA as SvVirtAddr>::flush_tlb(vaddr);
    }
}

/// Sv39: Page-Based 39-bit (3 levels) Virtual-Memory System.
pub type Sv39PageTable<'a, H> = PageTable<'a, Sv39MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv39 non-owning page table view.
pub type Sv39PageTableView<'a, H> = PageTableView<'a, Sv39MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv39 mutable non-owning page table view.
pub type Sv39PageTableViewMut<'a, H> =
    PageTableViewMut<'a, Sv39MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv39 page table cursor.
pub type Sv39PageTableCursor<'b, 'a, H> =
    PageTableCursor<'b, 'a, Sv39MetaData<VirtualAddress>, Rv64PTE, H>;

/// Sv48: Page-Based 48-bit (4 levels) Virtual-Memory System.
pub type Sv48PageTable<'a, H> = PageTable<'a, Sv48MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv48 non-owning page table view.
pub type Sv48PageTableView<'a, H> = PageTableView<'a, Sv48MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv48 mutable non-owning page table view.
pub type Sv48PageTableViewMut<'a, H> =
    PageTableViewMut<'a, Sv48MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv48 page table cursor.
pub type Sv48PageTableCursor<'b, 'a, H> =
    PageTableCursor<'b, 'a, Sv48MetaData<VirtualAddress>, Rv64PTE, H>;

/// Sv57: Page-Based 57-bit (5 levels) Virtual-Memory System.
pub type Sv57PageTable<'a, H> = PageTable<'a, Sv57MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv57 non-owning page table view.
pub type Sv57PageTableView<'a, H> = PageTableView<'a, Sv57MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv57 mutable non-owning page table view.
pub type Sv57PageTableViewMut<'a, H> =
    PageTableViewMut<'a, Sv57MetaData<VirtualAddress>, Rv64PTE, H>;
/// Sv57 page table cursor.
pub type Sv57PageTableCursor<'b, 'a, H> =
    PageTableCursor<'b, 'a, Sv57MetaData<VirtualAddress>, Rv64PTE, H>;
