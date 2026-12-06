use std::{
    alloc::{self, Layout},
    cell::RefCell,
    collections::{HashMap, HashSet},
    marker::PhantomData,
};

use chaludos_address::{
    PageSize, PhysicalAddress, VirtualAddress, initialize_physical_address_bits,
};
use page_table_entry::{GenericPTE, MappingFlags};
use page_table_multiarch::{
    PageTable, PagingHandler, PagingMetaData, PagingResult,
};
#[cfg(target_arch = "x86_64")]
use page_table_multiarch::PagingTlb;
use rand::{RngExt, SeedableRng, rngs::SmallRng};

/// Creates a layout for allocating `num` pages with alignment of `2^align_pow2`
/// pages.
const fn pages_layout(num: usize, align: usize) -> Layout {
    if !align.is_power_of_two() {
        panic!("alignment must be a power of two");
    }
    if align % 4096 != 0 {
        panic!("alignment must be a multiple of 4K");
    }
    unsafe { Layout::from_size_align_unchecked(4096 * num, align) }
}

thread_local! {
    static ALLOCATED: RefCell<HashSet<usize>> = RefCell::default();
    static ALIGN: RefCell<HashMap<usize, usize>> = RefCell::default();
}

struct TrackPagingHandler<M: PagingMetaData>(PhantomData<M>);

#[cfg(target_arch = "x86_64")]
struct TwoLevelTableGeometry;

#[cfg(target_arch = "x86_64")]
impl PagingMetaData for TwoLevelTableGeometry {
    const LEVELS: usize = 2;
    const PA_MAX_BITS: usize = 52;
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

    fn page_size(level: usize) -> Option<PageSize> {
        match level {
            0 => Some(PageSize::Size1M),
            1 => Some(PageSize::Size4K),
            _ => None,
        }
    }

    fn table_alignment(level: usize) -> usize {
        if level == 0 { 16 * 1024 } else { PageSize::SZ_4K.value() }
    }
}

#[cfg(target_arch = "x86_64")]
impl PagingTlb for TwoLevelTableGeometry {
    type VirtAddr = VirtualAddress;

    fn flush_tlb(_vaddr: Option<Self::VirtAddr>) {}
}

unsafe impl<M: PagingMetaData> PagingHandler for TrackPagingHandler<M> {
    fn alloc_frames(&self, num: usize, align: usize) -> Option<PhysicalAddress> {
        let layout = pages_layout(num, align);
        let ptr = unsafe { alloc::alloc(layout) } as usize;
        assert!(
            M::paddr_is_valid(PhysicalAddress::try_from(ptr).unwrap()),
            "allocated frame address exceeds PA_MAX_BITS"
        );
        ALLOCATED.with_borrow_mut(|it| {
            for i in 0..num {
                it.insert(ptr + i * 4096);
            }
        });
        ALIGN.with_borrow_mut(|it| {
            it.insert(ptr, align);
        });
        PhysicalAddress::try_from(ptr).ok()
    }

    fn dealloc_frames(&self, paddr: PhysicalAddress, num: usize) {
        let ptr = paddr.to_usize().unwrap();
        ALLOCATED.with_borrow_mut(|it| {
            for i in 0..num {
                let addr = ptr + i * 4096;
                assert!(it.remove(&addr), "dealloc a frame that was not allocated");
            }
        });
        let align = ALIGN.with_borrow_mut(|it| {
            it.remove(&ptr)
                .expect("dealloc frames that were not allocated")
        });
        let layout = pages_layout(num, align);
        unsafe {
            alloc::dealloc(ptr as _, layout);
        }
    }

    fn phys_to_virt(&self, paddr: PhysicalAddress) -> VirtualAddress {
        assert!(paddr.to_usize().unwrap() > 0);
        VirtualAddress::new(paddr.to_usize().unwrap())
    }
}

fn run_test_for<M: PagingMetaData<VirtAddr = VirtualAddress>, PTE: GenericPTE>() -> PagingResult<()>
{
    initialize_physical_address_bits(M::PA_MAX_BITS as u8).unwrap();
    ALLOCATED.with_borrow_mut(|it| {
        it.clear();
    });

    let vaddr_mask = ((1u64 << (M::VA_MAX_BITS - 1)) - 1) & !0xfff;
    let paddr_mask = ((1u64 << M::PA_MAX_BITS) - 1) & !0xfff;

    let allocator = TrackPagingHandler(PhantomData);
    let mut table = PageTable::<M, PTE, TrackPagingHandler<M>>::try_new(&allocator).unwrap();
    let mut pages = HashSet::new();
    let mut rng = SmallRng::seed_from_u64(1234);

    for _ in 0..2048 {
        let mut cursor = table.cursor();
        if rng.random_ratio(3, 4) || pages.is_empty() {
            // insert a mapping
            let addr = loop {
                let addr = rng.random::<u64>() & vaddr_mask;
                if pages.insert(addr) {
                    break addr;
                }
            };
            cursor.map(
                VirtualAddress::new(addr as usize),
                PhysicalAddress::try_from((rng.random::<u64>() & paddr_mask) as usize).unwrap(),
                PageSize::Size4K,
                MappingFlags::READ | MappingFlags::WRITE,
            )?;
        } else {
            // remove a mapping
            let addr = *pages.iter().next().unwrap();
            cursor.unmap(VirtualAddress::new(addr as usize))?;
            pages.remove(&addr);
        }
    }

    drop(table);
    assert_eq!(
        ALLOCATED.with_borrow(|it| it.len()),
        0,
        "Some frames were not deallocated"
    );

    Ok(())
}

#[cfg(target_pointer_width = "32")]
fn run_test_for_32bit<M: PagingMetaData<VirtAddr = VirtualAddress>, PTE: GenericPTE>()
-> PagingResult<()> {
    initialize_physical_address_bits(M::PA_MAX_BITS as u8).unwrap();
    use page_table_multiarch::PageTable32;
    ALLOCATED.with_borrow_mut(|it| {
        it.clear();
    });

    let vaddr_mask = ((1u64 << (M::VA_MAX_BITS - 1)) - 1) & !0xfff;

    let allocator = TrackPagingHandler(PhantomData);
    let mut table = PageTable32::<M, PTE, TrackPagingHandler<M>>::try_new(&allocator).unwrap();
    let mut pages = HashSet::new();
    let mut rng = SmallRng::seed_from_u64(5678);
    for _ in 0..512 {
        // Fewer iterations for 32-bit to avoid address space exhaustion
        if rng.random_ratio(3, 4) || pages.is_empty() {
            // insert a mapping
            let addr = loop {
                let addr = rng.random::<u32>() & (vaddr_mask as u32);
                if pages.insert(addr as u64) {
                    break addr as u64;
                }
            };
            table.cursor().map(
                VirtualAddress::new(addr as usize),
                PhysicalAddress::try_from((rng.random::<u32>() & (vaddr_mask as u32)) as usize)
                    .unwrap(),
                PageSize::Size4K,
                MappingFlags::READ | MappingFlags::WRITE,
            )?;
        } else {
            // remove a mapping
            let addr = *pages.iter().next().unwrap();
            table.cursor().unmap(VirtualAddress::new(addr as usize))?.2;
            pages.remove(&addr);
        }
    }

    drop(table);
    assert_eq!(
        ALLOCATED.with_borrow(|it| it.len()),
        0,
        "Some frames were not deallocated"
    );

    Ok(())
}

#[test]
#[cfg(any(target_arch = "arm", docsrs))]
#[cfg(target_pointer_width = "32")]
fn test_dealloc_arm32() -> PagingResult<()> {
    run_test_for_32bit::<
        page_table_multiarch::arm::A32PagingMetaData,
        page_table_entry::arm::A32PTE,
    >()?;
    Ok(())
}

#[test]
#[cfg(any(target_arch = "x86_64", docsrs))]
fn test_dealloc_x86() -> PagingResult<()> {
    run_test_for::<
        page_table_multiarch::x86_64::X64PagingMetaData,
        page_table_entry::x86_64::X64PTE,
    >()?;
    run_test_for::<
        page_table_multiarch::x86_64::X64PagingMetaData<5>,
        page_table_entry::x86_64::X64PTE,
    >()?;
    Ok(())
}

#[test]
#[cfg(target_arch = "x86_64")]
fn test_x86_32_pte_layout_and_pae_geometry() {
    use page_table_entry::x86_32::{X86NonPAEPTE, X86PAEPTE, X86PTE};
    use page_table_multiarch::x86_32::{
        X86NonPAEPagingMetaData, X86PAEPagingMetaData, X86PagingMetaData,
    };

    initialize_physical_address_bits(52).unwrap();
    assert_eq!(core::mem::size_of::<X86NonPAEPTE>(), 4);
    assert_eq!(core::mem::size_of::<X86PAEPTE>(), 8);
    #[cfg(feature = "pae")]
    assert_eq!(core::mem::size_of::<X86PTE>(), 8);
    #[cfg(not(feature = "pae"))]
    assert_eq!(core::mem::size_of::<X86PTE>(), 4);

    assert_eq!(X86NonPAEPagingMetaData::LEVELS, 2);
    assert_eq!(X86NonPAEPagingMetaData::table_entries(0), 1024);
    assert_eq!(
        X86NonPAEPagingMetaData::page_size(0),
        Some(PageSize::Size4M)
    );
    assert_eq!(X86PAEPagingMetaData::LEVELS, 3);
    assert_eq!(X86PAEPagingMetaData::table_entries(0), 4);
    assert_eq!(X86PAEPagingMetaData::table_entries(1), 512);
    assert!(!X86PAEPagingMetaData::root_paddr_is_valid(
        PhysicalAddress::try_from(1_u64 << 32).unwrap()
    ));

    #[cfg(feature = "pae")]
    assert_eq!(X86PagingMetaData::LEVELS, 3);
    #[cfg(not(feature = "pae"))]
    assert_eq!(X86PagingMetaData::LEVELS, 2);

    let flags = MappingFlags::READ | MappingFlags::WRITE;
    let large_4m = X86NonPAEPTE::new_page(
        PhysicalAddress::try_from(0x400000_u32).unwrap(),
        flags,
        true,
    )
    .unwrap();
    assert_eq!(
        large_4m.paddr().unwrap(),
        PhysicalAddress::try_from(0x400000_u32).unwrap()
    );
    assert_ne!(large_4m.bits() & (1 << 7), 0);

    let pae_addr = PhysicalAddress::try_from(0x1_2340_0000_u64).unwrap();
    let large_2m = X86PAEPTE::new_page(pae_addr, flags, true).unwrap();
    assert_eq!(large_2m.bits() & (1 << 63), 1 << 63);
    assert_eq!(large_2m.paddr().unwrap(), pae_addr);
    let top_level_table =
        X86PAEPTE::new_table_at_level(PhysicalAddress::try_from(0x1000_u32).unwrap(), 0).unwrap();
    assert_eq!(top_level_table.bits() & 0x7, 1);
    let high_page_directory =
        X86PAEPTE::new_table_at_level(PhysicalAddress::try_from(1_u64 << 32).unwrap(), 0).unwrap();
    assert_eq!(
        high_page_directory.paddr().unwrap(),
        PhysicalAddress::try_from(1_u64 << 32).unwrap()
    );
    assert!(
        X86PAEPTE::new_page(
            PhysicalAddress::try_from(1_u64 << 36).unwrap(),
            flags,
            false,
        )
        .is_err()
    );
}

#[test]
#[cfg(target_arch = "x86_64")]
fn test_owner_and_borrowed_views() -> PagingResult<()> {
    use page_table_multiarch::x86_64::{X64PagingMetaData, X64PageTable};

    initialize_physical_address_bits(52).unwrap();
    ALLOCATED.with_borrow_mut(|it| it.clear());
    let allocator = TrackPagingHandler(PhantomData);
    let mut table = X64PageTable::<TrackPagingHandler<X64PagingMetaData>>::try_new(&allocator)?;
    let vaddr = VirtualAddress::new(0x4000);
    let paddr = PhysicalAddress::try_from(0x8000_u32).unwrap();
    let flags = MappingFlags::READ | MappingFlags::WRITE;

    table
        .view_mut()
        .map(vaddr, paddr, PageSize::Size4K, flags)?;
    assert_eq!(
        table.view().query(vaddr),
        Ok((paddr, flags, PageSize::Size4K))
    );
    drop(table);
    assert_eq!(ALLOCATED.with_borrow(|it| it.len()), 0);
    Ok(())
}

#[test]
#[cfg(target_arch = "x86_64")]
fn test_geometry_driven_two_level_walk() -> PagingResult<()> {
    initialize_physical_address_bits(52).unwrap();
    ALLOCATED.with_borrow_mut(|it| it.clear());
    let allocator = TrackPagingHandler(PhantomData);
    let mut table = PageTable::<
        TwoLevelTableGeometry,
        page_table_entry::x86_64::X64PTE,
        TrackPagingHandler<TwoLevelTableGeometry>,
    >::try_new(&allocator)?;
    assert_eq!(table.root_paddr().to_usize().unwrap() % (16 * 1024), 0);

    let first = VirtualAddress::new(0x1000);
    let second = VirtualAddress::new(0x10_1000);
    let flags = MappingFlags::READ | MappingFlags::WRITE;
    {
        let mut cursor = table.cursor();
        cursor.map(
            first,
            PhysicalAddress::try_from(0x20_0000_u32).unwrap(),
            PageSize::Size4K,
            flags,
        )?;
        cursor.map(
            second,
            PhysicalAddress::try_from(0x30_0000_u32).unwrap(),
            PageSize::Size4K,
            flags,
        )?;
    }
    assert_eq!(
        table.query(first),
        Ok((
            PhysicalAddress::try_from(0x20_0000_u32).unwrap(),
            flags,
            PageSize::Size4K
        ))
    );
    assert_eq!(
        table.query(second),
        Ok((
            PhysicalAddress::try_from(0x30_0000_u32).unwrap(),
            flags,
            PageSize::Size4K
        ))
    );
    drop(table);
    assert_eq!(ALLOCATED.with_borrow(|it| it.len()), 0);
    Ok(())
}

#[test]
#[cfg(all(target_arch = "x86_64", feature = "copy-from"))]
fn test_copy_from_clones_tables_independently() -> PagingResult<()> {
    use page_table_multiarch::x86_64::{X64PagingMetaData, X64PageTable};

    initialize_physical_address_bits(52).unwrap();
    ALLOCATED.with_borrow_mut(|it| it.clear());
    let allocator = TrackPagingHandler(PhantomData);
    type Meta = X64PagingMetaData<4>;
    type Table<'a> = X64PageTable<'a, TrackPagingHandler<Meta>>;
    let mut source = Table::try_new(&allocator)?;
    let mut destination = Table::try_new(&allocator)?;
    let vaddr = VirtualAddress::new(0x4000);
    let paddr = PhysicalAddress::try_from(0x8000_u32).unwrap();
    let flags = MappingFlags::READ | MappingFlags::WRITE;
    source.cursor().map(vaddr, paddr, PageSize::Size4K, flags)?;
    destination.cursor().copy_from(&source, vaddr, 0x1000)?;
    assert_eq!(
        destination.query(vaddr),
        Ok((paddr, flags, PageSize::Size4K))
    );

    drop(source);
    assert_eq!(
        destination.query(vaddr),
        Ok((paddr, flags, PageSize::Size4K))
    );
    drop(destination);
    assert_eq!(ALLOCATED.with_borrow(|it| it.len()), 0);
    Ok(())
}

#[test]
#[cfg(target_arch = "x86_64")]
fn test_x86_five_level_distinguishes_addresses_above_48_bits() -> PagingResult<()> {
    use page_table_multiarch::x86_64::X64PagingMetaData;

    initialize_physical_address_bits(52).unwrap();
    let allocator = TrackPagingHandler(PhantomData);
    let mut table = PageTable::<
        X64PagingMetaData<5>,
        page_table_entry::x86_64::X64PTE,
        TrackPagingHandler<X64PagingMetaData<5>>,
    >::try_new(&allocator)?;
    let low = VirtualAddress::new(0x1000);
    let high = VirtualAddress::new((1 << 48) | 0x1000);
    let low_physical = PhysicalAddress::try_from(0x2000_u32).unwrap();
    let high_physical = PhysicalAddress::try_from(0x3000_u32).unwrap();
    let flags = MappingFlags::READ | MappingFlags::WRITE;
    {
        let mut cursor = table.cursor();
        cursor.map(low, low_physical, PageSize::Size4K, flags)?;
        cursor.map(high, high_physical, PageSize::Size4K, flags)?;
    }

    assert_eq!(
        table.query(low),
        Ok((low_physical, flags, PageSize::Size4K))
    );
    assert_eq!(
        table.query(high),
        Ok((high_physical, flags, PageSize::Size4K))
    );
    let walked = RefCell::new(Vec::new());
    let record_address =
        |_: usize, _: usize, vaddr: VirtualAddress, _: &page_table_entry::x86_64::X64PTE| {
            let address: usize = vaddr.into();
            walked.borrow_mut().push(address);
        };
    table.walk(100, Some(&record_address), None);
    assert!(walked.borrow().contains(&((1 << 48) | 0x1000)));
    assert_eq!(
        table.query(VirtualAddress::new(1 << 57)),
        Err(page_table_multiarch::PagingError::InvalidVirtualAddress)
    );
    Ok(())
}

#[test]
#[cfg(any(target_arch = "riscv32", target_arch = "riscv64", docsrs))]
fn test_dealloc_riscv() -> PagingResult<()> {
    run_test_for::<
        page_table_multiarch::riscv::Sv39MetaData<VirtualAddress>,
        page_table_entry::riscv::Rv64PTE,
    >()?;
    run_test_for::<
        page_table_multiarch::riscv::Sv48MetaData<VirtualAddress>,
        page_table_entry::riscv::Rv64PTE,
    >()?;
    run_test_for::<
        page_table_multiarch::riscv::Sv57MetaData<VirtualAddress>,
        page_table_entry::riscv::Rv64PTE,
    >()?;
    Ok(())
}

#[test]
#[cfg(any(target_arch = "aarch64", docsrs))]
fn test_dealloc_aarch64() -> PagingResult<()> {
    run_test_for::<
        page_table_multiarch::aarch64::A64PagingMetaData,
        page_table_entry::aarch64::A64PTE,
    >()?;
    Ok(())
}

#[test]
#[cfg(target_arch = "aarch64")]
fn test_aarch64_d128_page_sizes_and_permissions() -> PagingResult<()> {
    use page_table_entry::aarch64::A64D128PTE;
    use page_table_multiarch::aarch64::{A64D128PageTable, A64D128PagingMetaData};

    initialize_physical_address_bits(56).unwrap();
    ALLOCATED.with_borrow_mut(|it| it.clear());
    let allocator = TrackPagingHandler(PhantomData);
    type Meta = A64D128PagingMetaData<52>;
    let mut table = A64D128PageTable::<TrackPagingHandler<Meta>, 52>::try_new(&allocator)?;
    assert_eq!(core::mem::size_of::<A64D128PTE>(), 16);
    assert_eq!(Meta::LEVELS, 5);
    assert_eq!(Meta::VA_MAX_BITS, 52);
    assert_eq!(Meta::table_entries(0), 256);
    assert_eq!(Meta::table_entries(1), 256);

    let flags = MappingFlags::READ | MappingFlags::WRITE | MappingFlags::USER;
    let page_256m = (
        VirtualAddress::new(0x1000_0000),
        PhysicalAddress::try_from(0x2000_0000_u32).unwrap(),
        PageSize::Size256M,
    );
    let page_1m = (
        VirtualAddress::new(0x2000_0000),
        PhysicalAddress::try_from(0x3000_0000_u32).unwrap(),
        PageSize::Size1M,
    );
    let page_4k = (
        VirtualAddress::new(0x3000_1000),
        PhysicalAddress::try_from(0x4000_0000_u32).unwrap(),
        PageSize::Size4K,
    );

    for (vaddr, paddr, size) in [page_256m, page_1m, page_4k] {
        table.cursor().map(vaddr, paddr, size, flags)?;
        assert_eq!(table.query(vaddr), Ok((paddr, flags, size)));
    }

    let high_vaddr = VirtualAddress::new(0xFFFA_0000_0040_0000);
    let high_paddr = PhysicalAddress::try_from(0x5000_u32).unwrap();
    table
        .cursor()
        .map(high_vaddr, high_paddr, PageSize::Size4K, flags)?;
    assert_eq!(
        table.query(high_vaddr),
        Ok((high_paddr, flags, PageSize::Size4K))
    );

    let protected = MappingFlags::READ | MappingFlags::USER;
    assert_eq!(
        table.cursor().protect(page_256m.0, protected)?,
        PageSize::Size256M
    );
    assert_eq!(
        table.query(page_256m.0),
        Ok((page_256m.1, protected, PageSize::Size256M))
    );

    drop(table);
    assert_eq!(ALLOCATED.with_borrow(|it| it.len()), 0);
    Ok(())
}

#[test]
#[cfg(any(target_arch = "loongarch64", docsrs))]
fn test_dealloc_loongarch64() -> PagingResult<()> {
    run_test_for::<
        page_table_multiarch::loongarch64::LA64MetaData,
        page_table_entry::loongarch64::LA64PTE,
    >()?;
    Ok(())
}
