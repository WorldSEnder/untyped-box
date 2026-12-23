use core::{
    alloc::{Allocator, Layout},
    mem::MaybeUninit,
    ptr::NonNull,
};

use alloc::{boxed::Box, vec::Vec};

use crate::Allocation;

/// Error when converting an [Allocation] to a [Box].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum BoxConversionError {
    /// Indicates that the layout of the requested type does not match the layout of the allocation.
    LayoutMismatch {
        /// expected layout for the requested type
        expected: Layout,
        /// layout of the allocation
        allocated: Layout,
    },
}

impl BoxConversionError {
    fn layout_mismatch(expected: Layout, allocated: Layout) -> Self {
        Self::LayoutMismatch {
            expected,
            allocated,
        }
    }
}

/// Error when converting an [Allocation] to a [Vec].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum VecConversionError {
    /// Indicates an alignment mismatch of the requested element type and the allocation.
    AlignMismatch {
        /// expected alignment for the requested type
        expected: usize,
        /// actual alignment of the allocation
        allocated: usize,
    },
    /// Indicates that there is some slack capacity when trying to fit a whole multiple of
    /// elements into the allocated memory to determine the vec's capacity.
    SlackCapacity {
        /// size of the requested element
        element_size: usize,
        /// allocated capacity in bytes
        allocated: usize,
    },
    /// Tried to convert to a Vec of ZSTs. This is currently not supported due to ambiguity
    /// of the requested capacity. Even if the allocation is zero-sized, we can fit an
    /// arbitrary amount of elements as capacity.
    ///
    /// If you need this conversion to succeed, open an issue.
    ZeroSizedElements,
}

impl VecConversionError {
    fn align_mismatch(expected: usize, allocated: usize) -> Self {
        Self::AlignMismatch {
            expected,
            allocated,
        }
    }
    fn slack_capacity(element_size: usize, allocated: usize) -> Self {
        Self::SlackCapacity {
            element_size,
            allocated,
        }
    }
    fn zero_sized_elements() -> Self {
        Self::ZeroSizedElements
    }
}

impl<T, A: Allocator> TryFrom<crate::Allocation<A>> for Box<MaybeUninit<T>, A> {
    type Error = BoxConversionError;
    fn try_from(alloc: crate::Allocation<A>) -> Result<Self, Self::Error> {
        alloc.try_into_box::<T>()
    }
}

fn check_box_layout<A: Allocator, T>(allocation: &Allocation<A>) -> Result<(), BoxConversionError> {
    let expected = Layout::new::<T>();
    let actual = allocation.layout();
    if expected != actual {
        return Err(BoxConversionError::layout_mismatch(expected, actual));
    }
    Ok(())
}
// TODO: conversion for unsized box/pointer metadata
// TODO: conversion to ThinBox?

fn check_vec_layout<A: Allocator, T>(
    allocation: &Allocation<A>,
) -> Result<usize, VecConversionError> {
    let expected = Layout::new::<T>();
    let actual = allocation.layout();
    let element_align = expected.align();
    let alloc_align = actual.align();
    if element_align != alloc_align {
        return Err(VecConversionError::align_mismatch(
            element_align,
            alloc_align,
        ));
    }
    let element_size = expected.size();
    let byte_capacity = actual.size();
    #[allow(clippy::manual_is_multiple_of)] // would require MSRV of 1.87
    if (element_size == 0 && byte_capacity != 0) || byte_capacity % element_size != 0 {
        return Err(VecConversionError::slack_capacity(
            element_size,
            byte_capacity,
        ));
    }
    if element_size == 0 {
        // Can not determine a capacity.
        // We can not make up ZSTs on the spot, so a capacity of 0 makes sense.
        // TODO: let the user provide a capacity hint?
        return Err(VecConversionError::zero_sized_elements());
    }

    let element_capacity = byte_capacity / element_size;
    debug_assert!(byte_capacity == element_size * element_capacity);
    Ok(element_capacity)
}

impl<T> TryFrom<crate::Allocation> for Vec<T> {
    type Error = VecConversionError;

    fn try_from(value: crate::Allocation) -> Result<Self, Self::Error> {
        value.try_into_vec()
    }
}

impl<A: Allocator> crate::Allocation<A> {
    /// Convert the allocation into a box.
    ///
    /// This fails if the allocated layout does not match the requested type. The value might not be initialized,
    /// use [`Box::assume_init`] in case you have initialized the memory of this allocation correctly.
    ///
    /// See also the opposite conversion `Allocation as From<Box<_>>`.
    // TODO: add intro-doc link to `<Allocation as From<Box<_>>>`
    pub fn try_into_box<T>(self) -> Result<Box<MaybeUninit<T>, A>, BoxConversionError> {
        let () = check_box_layout::<_, T>(&self)?;
        // Commit to the conversion
        let (ptr, _, alloc) = self.into_parts_with_alloc();
        let ptr = ptr.as_ptr().cast();
        // SAFETY:
        Ok(unsafe { Box::from_raw_in(ptr, alloc) })
    }

    /// Convert the allocation into a [`Vec`].
    ///
    /// This fails if the allocated size is not a multiple of the requested element size, or if the element type is zero-sized.
    /// For the latter case, the capacity of the `Vec` would be ambiguous.
    ///
    /// The length of the returned vec is always set to `0` and has to be resized manually with [`Vec::set_len`].
    ///
    /// See also the opposite conversion `Allocation as From<Vec<_>>`.
    // TODO: add intro-doc link to `<Allocation as From<Vec<_>>>`
    pub fn try_into_vec<T>(self) -> Result<Vec<T, A>, VecConversionError> {
        let capacity = check_vec_layout::<_, T>(&self)?;
        let (ptr, _, alloc) = self.into_parts_with_alloc();
        let ptr = ptr.as_ptr().cast();
        Ok(unsafe { Vec::from_raw_parts_in(ptr, 0, capacity, alloc) })
    }
}

/// The value in the box will not be dropped, as if passed to [`forget`](core::mem::forget).
/// Use the inverse (fallible) conversion to recover the value.
///
/// ```
/// # use std::mem::MaybeUninit;
/// # use untyped_box::Allocation;
/// let boxed = Box::new(42);
/// let alloc: Allocation = boxed.into();
/// let boxed = alloc.try_into_box::<u32>().unwrap();
/// let boxed = unsafe { boxed.assume_init() };
/// assert_eq!(*boxed, 42);
/// ```
impl<T: ?Sized, A: Allocator> From<Box<T, A>> for crate::Allocation<A> {
    fn from(value: Box<T, A>) -> Self {
        let layout = Layout::for_value(&*value);
        let (ptr, alloc) = Box::into_raw_with_allocator(value);
        let ptr = unsafe { NonNull::new_unchecked(ptr) };
        unsafe { Self::from_parts_in(ptr.cast(), layout, alloc) }
    }
}

/// The values in the `Vec` will not be dropped, as if by a call to [`vec.set_len(0)`](Vec::set_len).
///
/// ```
/// # use std::mem::MaybeUninit;
/// # use untyped_box::Allocation;
/// let values = vec![42];
/// let alloc: Allocation = values.into();
/// let mut values = alloc.try_into_vec::<u32>().unwrap();
/// unsafe { values.set_len(1) };
/// assert_eq!(values, [42]);
/// ```
impl<T, A: Allocator> From<Vec<T, A>> for crate::Allocation<A> {
    fn from(value: Vec<T, A>) -> Self {
        let mut value = value;
        unsafe { value.set_len(0) };
        let layout = Layout::for_value(value.spare_capacity_mut());
        let (ptr, _, _, alloc) = value.into_raw_parts_with_allocator();
        let ptr = unsafe { NonNull::new_unchecked(ptr) };
        unsafe { Self::from_parts_in(ptr.cast(), layout, alloc) }
    }
}
