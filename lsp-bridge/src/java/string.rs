use std::ops::{Deref, DerefMut, Index, IndexMut, RangeFull};

use crate::java::string::convert::{UnknownEscapeSequenceError, decode_java_escape_sequences};

pub(crate) mod convert;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct JavaStr {
    inner: str,
}

impl JavaStr {
    pub fn from_inner(inner: &str) -> &JavaStr {
        unsafe { &*(inner as *const str as *const JavaStr) }
    }

    pub fn from_inner_mut(inner: &mut str) -> &mut JavaStr {
        unsafe { &mut *(inner as *mut str as *mut JavaStr) }
    }

    pub fn try_to_string(&self) -> Result<String, UnknownEscapeSequenceError> {
        self.try_into()
    }
}

impl<'a> TryInto<String> for &'a JavaStr {
    type Error = UnknownEscapeSequenceError;

    fn try_into(self) -> Result<String, Self::Error> {
        decode_java_escape_sequences(&self.inner)
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Hash)]
#[repr(transparent)]
pub struct JavaString {
    inner: String,
}

impl Index<RangeFull> for JavaString {
    type Output = JavaStr;

    fn index(&self, _index: RangeFull) -> &Self::Output {
        JavaStr::from_inner(self.inner.as_str())
    }
}

impl IndexMut<RangeFull> for JavaString {
    fn index_mut(&mut self, _index: RangeFull) -> &mut Self::Output {
        JavaStr::from_inner_mut(self.inner.as_mut_str())
    }
}

impl Deref for JavaString {
    type Target = JavaStr;

    fn deref(&self) -> &Self::Target {
        &self[..]
    }
}

impl DerefMut for JavaString {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self[..]
    }
}
