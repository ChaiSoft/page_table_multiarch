use core::{marker::PhantomData, ops::Deref};

use arrayvec::ArrayVec;
use chaludos_address::{AddressError, PageSize, PhysicalAddress, PhysicalAddressSize};

use crate::{
    GenericPTE, MappingFlags, PagingAllocator, PagingError, PagingMetaData, PagingResult,
    TlbFlusher,
};

/// Owns the root and all page-table frames allocated while editing it.
///
/// The physical-frame allocator is borrowed, not owned. The page-table
/// hierarchy is released through that allocator when this value is dropped.
/// Ensure the root is no longer active on any processor before dropping the
/// owner.
pub struct PageTableOwner<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> {
    root_paddr: PhysicalAddress,
    allocator: &'a A,
    _phantom: PhantomData<(M, PTE)>,
}

/// A read-only, non-owning view of a page-table hierarchy.
pub struct PageTableView<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> {
    root_paddr: PhysicalAddress,
    allocator: &'a A,
    _phantom: PhantomData<M>,
    _pte: PhantomData<PTE>,
}

/// A mutable, non-owning view of a page-table hierarchy.
///
/// Mutations that allocate intermediate tables use the supplied allocator,
/// but the view never releases the root or allocated tables. The external
/// owner of the hierarchy is responsible for their lifetime and for TLB
/// invalidation after edits.
pub struct PageTableViewMut<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> {
    root_paddr: PhysicalAddress,
    allocator: &'a A,
    _borrow: PhantomData<&'a mut ()>,
    _phantom: PhantomData<(M, PTE)>,
}

/// A mutable cursor which batches local TLB invalidations.
pub struct PageTableCursor<'b, 'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> {
    inner: &'b mut PageTableOwner<'a, M, PTE, A>,
    flusher: TlbFlusher<M>,
}

/// Compatibility alias for the owning page-table container.
pub type PageTable<'a, M, PTE, A> = PageTableOwner<'a, M, PTE, A>;
/// Compatibility alias for the owning page-table container.
pub type PageTable32<'a, M, PTE, A> = PageTableOwner<'a, M, PTE, A>;
/// Compatibility alias for the mutable page-table cursor.
pub type PageTable32Cursor<'b, 'a, M, PTE, A> = PageTableCursor<'b, 'a, M, PTE, A>;
/// Compatibility alias for the owning page-table container.
pub type PageTable64<'a, M, PTE, A> = PageTableOwner<'a, M, PTE, A>;
/// Compatibility alias for the mutable page-table cursor.
pub type PageTable64Cursor<'b, 'a, M, PTE, A> = PageTableCursor<'b, 'a, M, PTE, A>;

fn table_frames<M: PagingMetaData, PTE: GenericPTE>(level: usize) -> usize {
    (M::table_entries(level) * core::mem::size_of::<PTE>()).div_ceil(PageSize::BASE.value())
}

fn allocate_table<M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator>(
    allocator: &A,
    level: usize,
) -> PagingResult<PhysicalAddress> {
    let entries = M::table_entries(level);
    let align = M::table_alignment(level);
    let Some(bytes) = entries.checked_mul(core::mem::size_of::<PTE>()) else {
        return Err(PagingError::UnsupportedLevelCount);
    };
    if entries == 0
        || !entries.is_power_of_two()
        || !align.is_power_of_two()
        || align < PageSize::BASE.value()
        || bytes > isize::MAX as usize
    {
        return Err(PagingError::UnsupportedLevelCount);
    }
    let frames = bytes.div_ceil(PageSize::BASE.value());
    let alignment = PhysicalAddressSize::try_from(align)?;
    let paddr = allocator
        .alloc_frames(frames, align)
        .ok_or(PagingError::NoMemory)?;
    if !M::paddr_is_valid(paddr) || (level == 0 && !M::root_paddr_is_valid(paddr)) {
        allocator.dealloc_frames(paddr, frames);
        return Err(PagingError::Address(
            AddressError::ExceedsPhysicalAddressWidth,
        ));
    }
    if !paddr.is_aligned_to(alignment) {
        allocator.dealloc_frames(paddr, frames);
        return Err(PagingError::NotAligned);
    }
    let ptr = allocator.phys_to_virt(paddr).as_mut_ptr();
    unsafe { core::ptr::write_bytes(ptr, 0, frames * PageSize::BASE.value()) };
    Ok(paddr)
}

#[derive(Clone, Copy)]
struct TableEntries<PTE: GenericPTE> {
    ptr: *mut PTE,
    len: usize,
}

impl<PTE: GenericPTE> TableEntries<PTE> {
    fn load(&self, index: usize) -> PTE {
        debug_assert!(index < self.len);
        unsafe { PTE::load(self.ptr.add(index)) }
    }

    fn store(&self, index: usize, entry: PTE) {
        debug_assert!(index < self.len);
        unsafe { PTE::store(self.ptr.add(index), entry) }
    }
}

/// # Safety
///
/// The allocator must provide a live, aligned mapping of the table at `paddr`
/// with at least `M::table_entries(level)` entries.
unsafe fn table_entries<M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator>(
    allocator: &A,
    paddr: PhysicalAddress,
    level: usize,
) -> TableEntries<PTE> {
    let ptr = allocator.phys_to_virt(paddr).as_mut_ptr() as *mut PTE;
    TableEntries {
        ptr,
        len: M::table_entries(level),
    }
}

/// # Safety
///
/// The caller must have exclusive access to this table hierarchy, and `paddr`
/// must identify a live, aligned table allocated for `PTE`.
unsafe fn table_entry_mut_ptr<PTE: GenericPTE, A: PagingAllocator>(
    allocator: &A,
    paddr: PhysicalAddress,
) -> *mut PTE {
    let ptr = allocator.phys_to_virt(paddr).as_mut_ptr() as *mut PTE;
    ptr
}

fn level_index<M: PagingMetaData>(vaddr: usize, level: usize) -> usize {
    (vaddr >> M::level_shift(level)) & (M::table_entries(level) - 1)
}

fn page_size_level<M: PagingMetaData>(page_size: PageSize) -> PagingResult<usize> {
    (0..M::LEVELS)
        .find(|&level| M::page_size(level) == Some(page_size))
        .ok_or(PagingError::UnsupportedPageSize)
}

impl<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> PageTableOwner<'a, M, PTE, A> {
    /// Allocates a new root page table using `allocator`.
    pub fn try_new(allocator: &'a A) -> PagingResult<Self> {
        if !(2..=5).contains(&M::LEVELS) {
            return Err(PagingError::UnsupportedLevelCount);
        }
        for level in 0..M::LEVELS {
            let shift = M::level_shift(level);
            let entries = M::table_entries(level);
            let alignment = M::table_alignment(level);
            let bytes = entries.checked_mul(core::mem::size_of::<PTE>());
            if shift >= usize::BITS as usize
                || entries == 0
                || !entries.is_power_of_two()
                || !alignment.is_power_of_two()
                || alignment < PageSize::BASE.value()
                || bytes.map_or(true, |size| size > isize::MAX as usize)
            {
                return Err(PagingError::UnsupportedLevelCount);
            }
        }
        if M::page_size(M::LEVELS - 1).is_none() {
            return Err(PagingError::UnsupportedLevelCount);
        }
        let root_paddr = allocate_table::<M, PTE, A>(allocator, 0)?;
        Ok(Self {
            root_paddr,
            allocator,
            _phantom: PhantomData,
        })
    }

    /// Returns the physical address of the root page table.
    pub const fn root_paddr(&self) -> PhysicalAddress {
        self.root_paddr
    }

    /// Creates a read-only view borrowing this owner.
    pub fn view(&self) -> PageTableView<'_, M, PTE, A> {
        PageTableView {
            root_paddr: self.root_paddr,
            allocator: self.allocator,
            _phantom: PhantomData,
            _pte: PhantomData,
        }
    }

    /// Creates a mutable view borrowing this owner.
    pub fn view_mut(&mut self) -> PageTableViewMut<'_, M, PTE, A> {
        PageTableViewMut {
            root_paddr: self.root_paddr,
            allocator: self.allocator,
            _borrow: PhantomData,
            _phantom: PhantomData,
        }
    }

    /// Queries the mapping starting at `vaddr`.
    pub fn query(
        &self,
        vaddr: M::VirtAddr,
    ) -> PagingResult<(PhysicalAddress, MappingFlags, PageSize)> {
        self.view().query(vaddr)
    }

    /// Walks the page table recursively, invoking callbacks before and after
    /// visiting each present entry.
    pub fn walk<F>(&self, limit: usize, pre_func: Option<&F>, post_func: Option<&F>)
    where
        F: Fn(usize, usize, M::VirtAddr, &PTE),
    {
        self.view().walk(limit, pre_func, post_func)
    }

    /// Creates a cursor to modify this page table.
    ///
    /// Local TLB invalidations are flushed when the cursor is dropped.
    pub fn cursor(&mut self) -> PageTableCursor<'_, 'a, M, PTE, A> {
        PageTableCursor {
            inner: self,
            flusher: TlbFlusher::None,
        }
    }

    fn dealloc_tree(&self, paddr: PhysicalAddress, level: usize) {
        let table = unsafe { table_entries::<M, PTE, A>(self.allocator, paddr, level) };
        if level + 1 < M::LEVELS {
            for index in 0..table.len {
                let entry = table.load(index);
                if entry.is_present() && !entry.is_huge() {
                    match entry.paddr() {
                        Ok(child) => self.dealloc_tree(child, level + 1),
                        Err(error) => {
                            log::error!("invalid physical address in page table entry: {error:?}")
                        }
                    }
                }
            }
        }
        self.allocator
            .dealloc_frames(paddr, table_frames::<M, PTE>(level));
    }

    #[cfg(feature = "copy-from")]
    fn clone_table_from(
        &self,
        source_allocator: &A,
        source_paddr: PhysicalAddress,
        level: usize,
    ) -> PagingResult<PhysicalAddress> {
        let destination_paddr = allocate_table::<M, PTE, A>(self.allocator, level)?;
        let source = unsafe { table_entries::<M, PTE, A>(source_allocator, source_paddr, level) };
        let destination =
            unsafe { table_entries::<M, PTE, A>(self.allocator, destination_paddr, level) };

        for index in 0..source.len {
            let source_entry = source.load(index);
            let mut destination_entry = source_entry;
            if level + 1 < M::LEVELS && source_entry.is_present() && !source_entry.is_huge() {
                let source_child = match source_entry.paddr() {
                    Ok(paddr) => paddr,
                    Err(error) => {
                        self.dealloc_tree(destination_paddr, level);
                        return Err(error.into());
                    }
                };
                if !M::paddr_is_valid(source_child) {
                    self.dealloc_tree(destination_paddr, level);
                    return Err(PagingError::Address(
                        AddressError::ExceedsPhysicalAddressWidth,
                    ));
                }
                let destination_child =
                    match self.clone_table_from(source_allocator, source_child, level + 1) {
                        Ok(paddr) => paddr,
                        Err(error) => {
                            self.dealloc_tree(destination_paddr, level);
                            return Err(error);
                        }
                    };
                if let Err(error) = destination_entry.set_paddr(destination_child) {
                    self.dealloc_tree(destination_child, level + 1);
                    self.dealloc_tree(destination_paddr, level);
                    return Err(error.into());
                }
            }
            destination.store(index, destination_entry);
        }
        Ok(destination_paddr)
    }

    /// Copy root entries from another owned table for the requested range.
    ///
    /// Intermediate tables are cloned, while leaf mappings continue to refer
    /// to the same physical pages. The destination owns the cloned tables.
    #[cfg(feature = "copy-from")]
    pub fn copy_from(&mut self, other: &Self, start: M::VirtAddr, size: usize) -> PagingResult {
        if size == 0 {
            return Ok(());
        }
        let start: usize = start.into();
        let end = start
            .checked_add(size - 1)
            .ok_or(PagingError::InvalidVirtualAddress)?;
        let start_idx = level_index::<M>(start, 0);
        let end_idx = level_index::<M>(end, 0) + 1;
        if end_idx < start_idx || end_idx > M::table_entries(0) {
            return Err(PagingError::InvalidVirtualAddress);
        }
        let src = unsafe { table_entries::<M, PTE, A>(other.allocator, other.root_paddr, 0) };
        let dst = unsafe { table_entries::<M, PTE, A>(self.allocator, self.root_paddr, 0) };
        for index in start_idx..end_idx {
            let old = dst.load(index);
            let source_entry = src.load(index);
            let mut destination_entry = source_entry;
            if source_entry.is_present() && !source_entry.is_huge() {
                let source_child = source_entry.paddr()?;
                if !M::paddr_is_valid(source_child) {
                    return Err(PagingError::Address(
                        AddressError::ExceedsPhysicalAddressWidth,
                    ));
                }
                let destination_child = self.clone_table_from(other.allocator, source_child, 1)?;
                if let Err(error) = destination_entry.set_paddr(destination_child) {
                    self.dealloc_tree(destination_child, 1);
                    return Err(error.into());
                }
            }
            if old.is_present() && !old.is_huge() {
                match old.paddr() {
                    Ok(child) => self.dealloc_tree(child, 1),
                    Err(error) => {
                        log::error!("invalid physical address in page table entry: {error:?}")
                    }
                }
            }
            dst.store(index, destination_entry);
        }
        Ok(())
    }
}

impl<M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> Drop
    for PageTableOwner<'_, M, PTE, A>
{
    fn drop(&mut self) {
        let table = unsafe { table_entries::<M, PTE, A>(self.allocator, self.root_paddr, 0) };
        if M::LEVELS > 1 {
            for index in 0..table.len {
                let entry = table.load(index);
                if entry.is_present() && !entry.is_huge() {
                    match entry.paddr() {
                        Ok(child) => self.dealloc_tree(child, 1),
                        Err(error) => {
                            log::error!("invalid physical address in page table entry: {error:?}")
                        }
                    }
                }
            }
        }
        self.allocator
            .dealloc_frames(self.root_paddr, table_frames::<M, PTE>(0));
    }
}

impl<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> PageTableView<'a, M, PTE, A> {
    /// Creates a non-owning view of an existing root table.
    ///
    /// # Safety
    ///
    /// `root_paddr` must identify a valid page table for `M` and `PTE`, and all
    /// referenced table frames must remain mapped and live for `'a`.
    pub unsafe fn from_root(root_paddr: PhysicalAddress, allocator: &'a A) -> Self {
        Self {
            root_paddr,
            allocator,
            _phantom: PhantomData,
            _pte: PhantomData,
        }
    }

    /// Returns the root table's physical address.
    pub const fn root_paddr(&self) -> PhysicalAddress {
        self.root_paddr
    }

    /// Queries the mapping starting at `vaddr`.
    pub fn query(
        &self,
        vaddr: M::VirtAddr,
    ) -> PagingResult<(PhysicalAddress, MappingFlags, PageSize)> {
        let (entry, size) = self.get_entry(vaddr)?;
        if !entry.is_present() {
            return Err(PagingError::NotMapped);
        }
        let offset = size.align_offset(vaddr.into());
        let paddr = entry
            .paddr()?
            .checked_add(PhysicalAddressSize::try_from(offset)?)?;
        Ok((paddr, entry.flags(), size))
    }

    /// Walks the page table recursively, invoking callbacks before and after
    /// visiting each present entry.
    pub fn walk<F>(&self, limit: usize, pre_func: Option<&F>, post_func: Option<&F>)
    where
        F: Fn(usize, usize, M::VirtAddr, &PTE),
    {
        if limit == 0 {
            return;
        }
        self.walk_recursive(
            unsafe { table_entries::<M, PTE, A>(self.allocator, self.root_paddr, 0) },
            0,
            0.into(),
            limit,
            pre_func,
            post_func,
        );
    }

    fn get_entry(&self, vaddr: M::VirtAddr) -> PagingResult<(PTE, PageSize)> {
        let address: usize = vaddr.into();
        if !M::vaddr_is_valid(address) {
            return Err(PagingError::InvalidVirtualAddress);
        }
        let mut table = unsafe { table_entries::<M, PTE, A>(self.allocator, self.root_paddr, 0) };
        for level in 0..M::LEVELS {
            let entry = table.load(level_index::<M>(address, level));
            if level + 1 == M::LEVELS || entry.is_huge() {
                let size = M::page_size(level).ok_or(PagingError::UnsupportedPageSize)?;
                if entry.is_huge() && !size.is_huge() {
                    return Err(PagingError::MappedToHugePage);
                }
                return Ok((entry, size));
            }
            if entry.is_unused() || !entry.is_present() {
                return Err(PagingError::NotMapped);
            }
            let paddr = entry.paddr()?;
            if !M::paddr_is_valid(paddr) {
                return Err(PagingError::Address(
                    AddressError::ExceedsPhysicalAddressWidth,
                ));
            }
            table = unsafe { table_entries::<M, PTE, A>(self.allocator, paddr, level + 1) };
        }
        Err(PagingError::UnsupportedLevelCount)
    }

    fn walk_recursive<F>(
        &self,
        table: TableEntries<PTE>,
        level: usize,
        start_vaddr: M::VirtAddr,
        limit: usize,
        pre_func: Option<&F>,
        post_func: Option<&F>,
    ) where
        F: Fn(usize, usize, M::VirtAddr, &PTE),
    {
        let start: usize = start_vaddr.into();
        let shift = M::level_shift(level);
        let mut visited = 0;
        for index in 0..table.len {
            let entry = table.load(index);
            let address = M::canonicalize_vaddr(start.wrapping_add(index << shift));
            let vaddr = address.into();
            if entry.is_present() {
                if let Some(func) = pre_func {
                    func(level, index, vaddr, &entry);
                }
                if level + 1 < M::LEVELS && !entry.is_huge() {
                    match entry.paddr() {
                        Ok(paddr) => {
                            let child = unsafe {
                                table_entries::<M, PTE, A>(self.allocator, paddr, level + 1)
                            };
                            self.walk_recursive(
                                child,
                                level + 1,
                                vaddr,
                                limit,
                                pre_func,
                                post_func,
                            );
                        }
                        Err(error) => {
                            log::error!("invalid physical address in page table entry: {error:?}")
                        }
                    }
                }
                if let Some(func) = post_func {
                    func(level, index, vaddr, &entry);
                }
                visited += 1;
                if visited >= limit {
                    break;
                }
            }
        }
    }
}

impl<'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> PageTableViewMut<'a, M, PTE, A> {
    /// Creates a mutable non-owning view of an existing root table.
    ///
    /// # Safety
    ///
    /// `root_paddr` must identify a valid page table for `M` and `PTE`, and
    /// there must be no other mutable view or owner accessing the hierarchy
    /// while this view is live.
    pub unsafe fn from_root(root_paddr: PhysicalAddress, allocator: &'a A) -> Self {
        Self {
            root_paddr,
            allocator,
            _borrow: PhantomData,
            _phantom: PhantomData,
        }
    }

    /// Returns the root table's physical address.
    pub const fn root_paddr(&self) -> PhysicalAddress {
        self.root_paddr
    }

    /// Queries the mapping starting at `vaddr`.
    pub fn query(
        &self,
        vaddr: M::VirtAddr,
    ) -> PagingResult<(PhysicalAddress, MappingFlags, PageSize)> {
        unsafe { PageTableView::<M, PTE, A>::from_root(self.root_paddr, self.allocator) }
            .query(vaddr)
    }

    /// Maps one page at the requested supported page size.
    pub fn map(
        &mut self,
        vaddr: M::VirtAddr,
        target: PhysicalAddress,
        page_size: PageSize,
        flags: MappingFlags,
    ) -> PagingResult {
        let alignment = PhysicalAddressSize::try_from(page_size.value())?;
        let target = target.align_down_to(alignment)?;
        if !M::paddr_is_valid(target) {
            return Err(PagingError::Address(
                AddressError::ExceedsPhysicalAddressWidth,
            ));
        }
        let level = page_size_level::<M>(page_size)?;
        let entry_ptr = self.get_entry_mut_or_create(vaddr, page_size)?;
        let entry = unsafe { PTE::load(entry_ptr) };
        if !entry.is_unused() {
            return Err(PagingError::AlreadyMapped);
        }
        unsafe {
            PTE::store(
                entry_ptr,
                PTE::new_page_at_level(target, flags, page_size.is_huge(), level)?,
            )
        };
        Ok(())
    }

    /// Remaps the mapping at `vaddr`.
    pub fn remap(
        &mut self,
        vaddr: M::VirtAddr,
        paddr: PhysicalAddress,
        flags: MappingFlags,
    ) -> PagingResult<PageSize> {
        let (entry_ptr, size) = self.get_entry_mut(vaddr)?;
        let mut entry = unsafe { PTE::load(entry_ptr) };
        let paddr = paddr.align_down_to(PhysicalAddressSize::try_from(size.value())?)?;
        if !M::paddr_is_valid(paddr) {
            return Err(PagingError::Address(
                AddressError::ExceedsPhysicalAddressWidth,
            ));
        }
        entry.set_paddr(paddr)?;
        entry.set_flags(flags, size.is_huge())?;
        unsafe { PTE::store(entry_ptr, entry) };
        Ok(size)
    }

    /// Updates the flags of the mapping at `vaddr`.
    pub fn protect(&mut self, vaddr: M::VirtAddr, flags: MappingFlags) -> PagingResult<PageSize> {
        let (entry_ptr, size) = self.get_entry_mut(vaddr)?;
        let mut entry = unsafe { PTE::load(entry_ptr) };
        if !entry.is_present() {
            return Err(PagingError::NotMapped);
        }
        entry.set_flags(flags, size.is_huge())?;
        unsafe { PTE::store(entry_ptr, entry) };
        Ok(size)
    }

    /// Removes the mapping at `vaddr`.
    pub fn unmap(
        &mut self,
        vaddr: M::VirtAddr,
    ) -> PagingResult<(PhysicalAddress, MappingFlags, PageSize)> {
        let (entry_ptr, size) = self.get_entry_mut(vaddr)?;
        let mut entry = unsafe { PTE::load(entry_ptr) };
        if !entry.is_present() {
            entry.clear();
            unsafe { PTE::store(entry_ptr, entry) };
            return Err(PagingError::NotMapped);
        }
        let paddr = entry.paddr()?;
        let flags = entry.flags();
        entry.clear();
        unsafe { PTE::store(entry_ptr, entry) };
        Ok((paddr, flags, size))
    }

    /// Maps a contiguous region, using the largest supported aligned page size
    /// when `allow_huge` is true.
    pub fn map_region(
        &mut self,
        vaddr: M::VirtAddr,
        get_paddr: impl Fn(M::VirtAddr) -> PhysicalAddress,
        size: usize,
        flags: MappingFlags,
        allow_huge: bool,
    ) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let current = M::VirtAddr::from(address);
            let paddr = get_paddr(current);
            let page_size = [
                PageSize::Size1G,
                PageSize::Size256M,
                PageSize::Size4M,
                PageSize::Size2M,
                PageSize::Size1M,
                PageSize::Size4K,
            ]
            .into_iter()
            .find(|page| {
                (0..M::LEVELS).any(|level| M::page_size(level) == Some(*page))
                    && (!page.is_huge() || allow_huge)
                    && page.is_aligned(address)
                    && PhysicalAddressSize::try_from(page.value())
                        .is_ok_and(|alignment| paddr.is_aligned_to(alignment))
                    && remaining >= page.value()
            })
            .ok_or(PagingError::UnsupportedPageSize)?;
            self.map(current, paddr, page_size, flags)?;
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    /// Removes a contiguous mapped region.
    pub fn unmap_region(&mut self, vaddr: M::VirtAddr, size: usize) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let (_, page_size) = self.get_entry_mut(M::VirtAddr::from(address))?;
            if !page_size.is_aligned(address) || page_size.value() > remaining {
                return Err(PagingError::NotAligned);
            }
            self.unmap(M::VirtAddr::from(address))?;
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    /// Updates flags over a contiguous region, ignoring unmapped 4K pages.
    pub fn protect_region(
        &mut self,
        vaddr: M::VirtAddr,
        size: usize,
        flags: MappingFlags,
    ) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let page_size = match self.get_entry_mut(M::VirtAddr::from(address)) {
                Ok((entry, page_size)) => {
                    if !page_size.is_aligned(address) || page_size.value() > remaining {
                        return Err(PagingError::NotAligned);
                    }
                    let mut entry_value = unsafe { PTE::load(entry) };
                    if entry_value.is_present() {
                        entry_value.set_flags(flags, page_size.is_huge())?;
                        unsafe { PTE::store(entry, entry_value) };
                    }
                    page_size
                }
                Err(PagingError::NotMapped) => PageSize::Size4K,
                Err(error) => return Err(error),
            };
            if !page_size.is_aligned(address) || page_size.value() > remaining {
                return Err(PagingError::NotAligned);
            }
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    fn get_entry_mut(&mut self, vaddr: M::VirtAddr) -> PagingResult<(*mut PTE, PageSize)> {
        let address: usize = vaddr.into();
        if !M::vaddr_is_valid(address) {
            return Err(PagingError::InvalidVirtualAddress);
        }
        let mut paddr = self.root_paddr;
        for level in 0..M::LEVELS {
            let index = level_index::<M>(address, level);
            let entry_ptr =
                unsafe { table_entry_mut_ptr::<PTE, A>(self.allocator, paddr).add(index) };
            let entry = unsafe { PTE::load(entry_ptr) };
            if level + 1 == M::LEVELS || entry.is_huge() {
                let size = M::page_size(level).ok_or(PagingError::UnsupportedPageSize)?;
                if entry.is_huge() && !size.is_huge() {
                    return Err(PagingError::MappedToHugePage);
                }
                return Ok((entry_ptr, size));
            }
            if entry.is_unused() || !entry.is_present() {
                return Err(PagingError::NotMapped);
            }
            paddr = entry.paddr()?;
            if !M::paddr_is_valid(paddr) {
                return Err(PagingError::Address(
                    AddressError::ExceedsPhysicalAddressWidth,
                ));
            }
        }
        Err(PagingError::UnsupportedLevelCount)
    }

    fn get_entry_mut_or_create(
        &mut self,
        vaddr: M::VirtAddr,
        page_size: PageSize,
    ) -> PagingResult<*mut PTE> {
        let address: usize = vaddr.into();
        if !M::vaddr_is_valid(address) {
            return Err(PagingError::InvalidVirtualAddress);
        }
        let target_level = page_size_level::<M>(page_size)?;
        let mut paddr = self.root_paddr;
        for level in 0..=target_level {
            let index = level_index::<M>(address, level);
            let entry_ptr =
                unsafe { table_entry_mut_ptr::<PTE, A>(self.allocator, paddr).add(index) };
            let entry = unsafe { PTE::load(entry_ptr) };
            if level == target_level {
                return Ok(entry_ptr);
            }
            if entry.is_unused() {
                let next_paddr = allocate_table::<M, PTE, A>(self.allocator, level + 1)?;
                let table_entry = match PTE::new_table_at_level(next_paddr, level) {
                    Ok(table_entry) => table_entry,
                    Err(error) => {
                        self.allocator
                            .dealloc_frames(next_paddr, table_frames::<M, PTE>(level + 1));
                        return Err(error.into());
                    }
                };
                unsafe { PTE::store(entry_ptr, table_entry) };
                paddr = next_paddr;
            } else {
                if entry.is_huge() {
                    return Err(PagingError::AlreadyMapped);
                }
                paddr = entry.paddr()?;
                if !M::paddr_is_valid(paddr) {
                    return Err(PagingError::Address(
                        AddressError::ExceedsPhysicalAddressWidth,
                    ));
                }
            }
        }
        Err(PagingError::UnsupportedLevelCount)
    }
}

impl<'b, 'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> Deref
    for PageTableCursor<'b, 'a, M, PTE, A>
{
    type Target = PageTableOwner<'a, M, PTE, A>;

    fn deref(&self) -> &Self::Target {
        self.inner
    }
}

impl<'b, 'a, M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator>
    PageTableCursor<'b, 'a, M, PTE, A>
{
    fn push(&mut self, vaddr: M::VirtAddr) {
        match self.flusher {
            TlbFlusher::None => {
                let mut addresses = ArrayVec::new();
                addresses.push(vaddr);
                self.flusher = TlbFlusher::Array(addresses);
            }
            TlbFlusher::Array(ref mut addresses) => {
                if addresses.try_push(vaddr).is_err() {
                    self.flusher = TlbFlusher::Full;
                }
            }
            TlbFlusher::Full => {}
        }
    }

    /// Maps one page and schedules its local TLB invalidation.
    pub fn map(
        &mut self,
        vaddr: M::VirtAddr,
        target: PhysicalAddress,
        page_size: PageSize,
        flags: MappingFlags,
    ) -> PagingResult {
        self.inner.view_mut().map(vaddr, target, page_size, flags)?;
        self.push(vaddr);
        Ok(())
    }

    /// Remaps an existing mapping and schedules its local TLB invalidation.
    pub fn remap(
        &mut self,
        vaddr: M::VirtAddr,
        paddr: PhysicalAddress,
        flags: MappingFlags,
    ) -> PagingResult<PageSize> {
        let size = self.inner.view_mut().remap(vaddr, paddr, flags)?;
        self.push(vaddr);
        Ok(size)
    }

    /// Changes mapping flags and schedules a local TLB invalidation.
    pub fn protect(&mut self, vaddr: M::VirtAddr, flags: MappingFlags) -> PagingResult<PageSize> {
        let size = self.inner.view_mut().protect(vaddr, flags)?;
        self.push(vaddr);
        Ok(size)
    }

    /// Removes a mapping and schedules a local TLB invalidation.
    pub fn unmap(
        &mut self,
        vaddr: M::VirtAddr,
    ) -> PagingResult<(PhysicalAddress, MappingFlags, PageSize)> {
        let result = self.inner.view_mut().unmap(vaddr)?;
        self.push(vaddr);
        Ok(result)
    }

    /// Maps a region and schedules local TLB invalidations for its pages.
    pub fn map_region(
        &mut self,
        vaddr: M::VirtAddr,
        get_paddr: impl Fn(M::VirtAddr) -> PhysicalAddress,
        size: usize,
        flags: MappingFlags,
        allow_huge: bool,
    ) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let current = M::VirtAddr::from(address);
            let paddr = get_paddr(current);
            let page_size = [
                PageSize::Size1G,
                PageSize::Size256M,
                PageSize::Size4M,
                PageSize::Size2M,
                PageSize::Size1M,
                PageSize::Size4K,
            ]
            .into_iter()
            .find(|page| {
                (0..M::LEVELS).any(|level| M::page_size(level) == Some(*page))
                    && (!page.is_huge() || allow_huge)
                    && page.is_aligned(address)
                    && PhysicalAddressSize::try_from(page.value())
                        .is_ok_and(|alignment| paddr.is_aligned_to(alignment))
                    && remaining >= page.value()
            })
            .ok_or(PagingError::UnsupportedPageSize)?;
            self.map(current, paddr, page_size, flags)?;
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    /// Removes a region and schedules local TLB invalidations.
    pub fn unmap_region(&mut self, vaddr: M::VirtAddr, size: usize) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let (_, page_size) = self
                .inner
                .view_mut()
                .get_entry_mut(M::VirtAddr::from(address))?;
            if !page_size.is_aligned(address) || page_size.value() > remaining {
                return Err(PagingError::NotAligned);
            }
            self.unmap(M::VirtAddr::from(address))?;
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    /// Updates flags over a region and schedules local TLB invalidations.
    pub fn protect_region(
        &mut self,
        vaddr: M::VirtAddr,
        size: usize,
        flags: MappingFlags,
    ) -> PagingResult {
        let mut address: usize = vaddr.into();
        let mut remaining = size;
        if !PageSize::Size4K.is_aligned(address) || !PageSize::Size4K.is_aligned(size) {
            return Err(PagingError::NotAligned);
        }
        while remaining != 0 {
            let (page_size, mapped) = match self
                .inner
                .view_mut()
                .get_entry_mut(M::VirtAddr::from(address))
            {
                Ok((entry, page_size)) => {
                    (page_size, unsafe { PTE::load(entry) }.is_present())
                }
                Err(PagingError::NotMapped) => (PageSize::Size4K, false),
                Err(error) => return Err(error),
            };
            if !page_size.is_aligned(address) || page_size.value() > remaining {
                return Err(PagingError::NotAligned);
            }
            if mapped {
                {
                    let mut view = self.inner.view_mut();
                    let (entry_ptr, _) = view.get_entry_mut(M::VirtAddr::from(address))?;
                    let mut entry = unsafe { PTE::load(entry_ptr) };
                    entry.set_flags(flags, page_size.is_huge())?;
                    unsafe { PTE::store(entry_ptr, entry) };
                }
                self.push(M::VirtAddr::from(address));
            }
            address = address.wrapping_add(page_size.value());
            remaining -= page_size.value();
        }
        Ok(())
    }

    /// Flushes all local invalidations queued by this cursor.
    pub fn flush(&mut self) {
        #[cfg(target_os = "none")]
        match &self.flusher {
            TlbFlusher::None => {}
            TlbFlusher::Array(addresses) => {
                for address in addresses {
                    M::flush_tlb(Some(*address));
                }
            }
            TlbFlusher::Full => M::flush_tlb(None),
        }
        self.flusher = TlbFlusher::None;
    }

    /// Copies root entries from another page table and schedules a full local
    /// TLB invalidation.
    #[cfg(feature = "copy-from")]
    pub fn copy_from(
        &mut self,
        other: &PageTableOwner<'a, M, PTE, A>,
        start: M::VirtAddr,
        size: usize,
    ) -> PagingResult {
        self.inner.copy_from(other, start, size)?;
        if size != 0 {
            self.flusher = TlbFlusher::Full;
        }
        Ok(())
    }
}

impl<M: PagingMetaData, PTE: GenericPTE, A: PagingAllocator> Drop
    for PageTableCursor<'_, '_, M, PTE, A>
{
    fn drop(&mut self) {
        self.flush();
    }
}

#[cfg(all(test, target_arch = "aarch64"))]
mod aarch64_d128_tests {
    use super::level_index;
    use crate::{PagingMetaData, aarch64::A64D128PagingMetaData};

    #[test]
    fn d128_root_geometry_matches_the_selected_virtual_address_width() {
        assert_eq!(A64D128PagingMetaData::<48>::table_entries(0), 16);
        assert_eq!(A64D128PagingMetaData::<52>::table_entries(0), 256);
        assert_eq!(A64D128PagingMetaData::<55>::table_entries(0), 2048);
        assert_eq!(A64D128PagingMetaData::<56>::table_entries(0), 4096);
        assert_eq!(
            A64D128PagingMetaData::<55>::table_alignment(0),
            32 * 1024
        );
        assert_eq!(
            A64D128PagingMetaData::<56>::table_alignment(0),
            64 * 1024
        );

        let address = 0xFFFA_0000_0040_0000usize;
        let low_48_bit_alias = address & ((1usize << 48) - 1);
        type Meta = A64D128PagingMetaData<52>;

        assert!(Meta::vaddr_is_valid(address));
        assert_eq!(level_index::<Meta>(address, 0), 0xA0);
        assert_ne!(
            level_index::<Meta>(address, 0),
            level_index::<Meta>(low_48_bit_alias, 0)
        );
    }
}
