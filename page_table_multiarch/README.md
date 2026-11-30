# page_table_multiarch

[![Crates.io](https://img.shields.io/crates/v/page_table_multiarch)](https://crates.io/crates/page_table_multiarch)
[![Docs.rs](https://docs.rs/page_table_multiarch/badge.svg)](https://docs.rs/page_table_multiarch)
[![CI](https://github.com/arceos-org/page_table_multiarch/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/arceos-org/page_table_multiarch/actions/workflows/ci.yml)

This crate provides generic, architecture-independent, and OS-free page table structures for various hardware architectures.

One geometry-driven walker supports the different table layouts used by the
supported architectures, including ARMv7 short descriptors and three- through
five-level tables. [`PageTableOwner`] owns its hierarchy while borrowing a
caller-provided [`PagingAllocator`]. [`PageTableView`] and
[`PageTableViewMut`] provide non-owning access to existing hierarchies. Mutable
views can allocate intermediate tables, but do not release them; their
external owner is responsible for that lifetime.

Page-table mutation and local TLB invalidation are exposed separately from
address-space activation; remote shootdown coordination remains the
operating system's responsibility.

- `M`: Architecture metadata implementing [`PagingMetaData`][3], including per-level table geometry.
- `PTE`: The architecture-dependent page table entry, requires to implement the [`GenericPTE`][4] trait.
- `A`: A caller-provided allocator implementing [`PagingAllocator`][5].

Currently supported architectures and page table structures:

- 32-bit x86: [`x86_32::X86PageTable`][14] (enable the `x86-pae` feature for PAE)
- x86: [`x86_64::X64PageTable`][6]
- x86 five-level: [`x86_64::X64PageTable5`][12]
- ARM (64-bit): [`aarch64::A64PageTable`][7]
- ARM VMSAv9-128 (4 KiB granule): [`aarch64::A64D128PageTable`][15]
- ARM (32-bit): [`arm::A32PageTable`][8]
- RISC-V: [`riscv::Sv39PageTable`][9], [`riscv::Sv48PageTable`][10], [`riscv::Sv57PageTable`][13]
- LoongArch64: [`loongarch64:LA64PageTable`][11]

[3]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/trait.PagingMetaData.html
[4]: https://docs.rs/page_table_entry/latest/page_table_entry/trait.GenericPTE.html
[5]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/trait.PagingAllocator.html
[6]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/x86_64/type.X64PageTable.html
[7]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/aarch64/type.A64PageTable.html
[8]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/arm/type.A32PageTable.html
[9]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/riscv/type.Sv39PageTable.html
[10]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/riscv/type.Sv48PageTable.html
[11]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/loongarch64/type.LA64PageTable.html
[12]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/x86_64/type.X64PageTable5.html
[13]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/riscv/type.Sv57PageTable.html
[14]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/x86_32/type.X86PageTable.html
[15]: https://docs.rs/page_table_multiarch/latest/page_table_multiarch/aarch64/type.A64D128PageTable.html

The `x86-pae` feature is a compile-time selection: without it, 32-bit x86 uses
two-level paging with 32-bit entries; with it, the selected page table uses
three-level PAE paging with 64-bit entries. PAE uses the shared address crate's
64-bit physical-address representation on 32-bit targets.

`A64D128PageTable` is an explicit VMSAv9-128 backend with 16-byte descriptors,
5-level 4 KiB-granule geometry, 48-bit virtual addresses, and 56-bit physical
addresses. It supports 1 MiB and 256 MiB block mappings. The caller must enable
FEAT_D128 and FEAT_S1PIE, and configure the permission-indirection policy
before activating this table; this crate does not configure translation
control registers or perform runtime feature detection. Other granules are not
yet supported.

## Examples (x86_64)

```rust
use chaludos_address::{
    initialize_physical_address_bits, PhysicalAddress, VirtualAddress,
};
use page_table_multiarch::x86_64::X64PageTable;
use page_table_multiarch::{MappingFlags, PageSize, PagingAllocator};

use core::alloc::Layout;

extern crate alloc;

struct PagingHandlerImpl;

unsafe impl PagingAllocator for PagingHandlerImpl {
    fn alloc_frames(&self, num_pages: usize, align: usize) -> Option<PhysicalAddress> {
        assert_eq!(align, 0x1000);
        let layout = Layout::from_size_align(num_pages * 0x1000, align).unwrap();
        let ptr = unsafe { alloc::alloc::alloc(layout) };
        PhysicalAddress::try_from(ptr as usize).ok()
    }

    fn dealloc_frames(&self, paddr: PhysicalAddress, num_pages: usize) {
        let layout = Layout::from_size_align(num_pages * 0x1000, 0x1000).unwrap();
        let ptr = paddr.to_usize().unwrap() as *mut u8;
        unsafe { alloc::alloc::dealloc(ptr, layout) };
    }

    fn phys_to_virt(&self, paddr: PhysicalAddress) -> VirtualAddress {
        VirtualAddress::new(paddr.to_usize().unwrap())
    }
}

initialize_physical_address_bits(52).unwrap();
let allocator = PagingHandlerImpl;
let vaddr = VirtualAddress::new(0xdead_beef_000);
let paddr = PhysicalAddress::try_from(0x2000_u32).unwrap();
let flags = MappingFlags::READ | MappingFlags::WRITE;
let mut pt = X64PageTable::<PagingHandlerImpl>::try_new(&allocator).unwrap();

assert_eq!(pt.root_paddr().to_usize().unwrap() % 0x1000, 0);
assert!(pt.cursor().map(vaddr, paddr, PageSize::Size4K, flags).is_ok());
assert_eq!(pt.query(vaddr), Ok((paddr, flags, PageSize::Size4K)));
```
