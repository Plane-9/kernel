use core::{borrow::Borrow, fmt, ops::Deref};

use alloc::{
    borrow::ToOwned,
    boxed::Box,
    string::{String, ToString},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PathBuf(String);

impl PathBuf {
    pub const fn new() -> Self {
        Self(String::new())
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self(String::with_capacity(capacity))
    }

    pub fn as_path(&self) -> &Path {
        self
    }

    pub fn leak<'a>(self) -> &'a mut Path {
        let s = Box::leak(self.0.into_boxed_str());
        unsafe { &mut *(s as *mut str as *mut Path) }
    }

    pub fn push<P: AsRef<Path>>(&mut self, path: P) {
        if !self.0.is_empty() {
            self.0.push('/');
        }
        self.0.push_str(path.as_ref().as_str());
    }

    pub fn pop(&mut self) -> Option<()> {
        if let Some(pos) = self.0.rfind('/') {
            self.0.truncate(pos);
            Some(())
        } else {
            None
        }
    }

    pub fn set_file_name(&mut self, file_name: &str) {
        if let Some(pos) = self.0.rfind('/') {
            self.0.truncate(pos + 1);
        } else {
            self.0.clear();
        }
        self.0.push_str(file_name);
    }

    pub fn set_extension(&mut self, extension: &str) {
        if let Some(pos) = self.0.rfind('.') {
            self.0.truncate(pos);
        }
        self.0.push('.');
        self.0.push_str(extension);
    }

    pub fn add_extension(&mut self, extension: &str) {
        self.0.push('.');
        self.0.push_str(extension);
    }

    pub fn into_string(self) -> String {
        self.0
    }

    pub fn capacity(&self) -> usize {
        self.0.capacity()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn reserve(&mut self, additional: usize) {
        self.0.reserve(additional);
    }

    pub fn display(&self) -> impl fmt::Display + '_ {
        &self.0
    }
}

impl Default for PathBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for PathBuf {
    type Target = Path;

    fn deref(&self) -> &Path {
        unsafe { &*(self.0.as_str() as *const str as *const Path) }
    }
}

impl<T> From<&T> for PathBuf
where
    T: AsRef<str>,
{
    fn from(s: &T) -> Self {
        Self(s.as_ref().to_string())
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Path(str);

impl Path {
    pub fn new(s: &str) -> &Self {
        unsafe { &*(s as *const str as *const Path) }
    }

    pub fn to_str(&self) -> Option<&str> {
        Some(&self.0)
    }

    pub fn to_string(&self) -> String {
        self.0.to_string()
    }

    pub fn to_path_buf(&self) -> PathBuf {
        PathBuf(self.0.to_string())
    }

    pub fn is_absolute(&self) -> bool {
        self.0.starts_with('/')
    }

    pub fn is_relative(&self) -> bool {
        !self.is_absolute()
    }

    pub fn has_root(&self) -> bool {
        self.0.starts_with('/')
    }

    pub fn parent(&self) -> Option<&Path> {
        if let Some(pos) = self.0.rfind('/') {
            Some(Self::new(&self.0[..pos]))
        } else {
            None
        }
    }

    pub fn file_name(&self) -> Option<&str> {
        self.0.rsplit('/').next()
    }

    pub fn strip_prefix<P: AsRef<Path>>(&self, base: P) -> Option<&Path> {
        if self.0.starts_with(&base.as_ref().0) {
            Some(Self::new(&self.0[base.as_ref().0.len()..]))
        } else {
            None
        }
    }

    pub fn trim_prefix<P: AsRef<Path>>(&self, base: P) -> &Path {
        if self.0.starts_with(&base.as_ref().0) {
            Self::new(&self.0[base.as_ref().0.len()..])
        } else {
            self
        }
    }

    pub fn starts_with<P: AsRef<Path>>(&self, base: P) -> bool {
        self.0.starts_with(&base.as_ref().0)
    }

    pub fn ends_with<P: AsRef<Path>>(&self, base: P) -> bool {
        self.0.ends_with(&base.as_ref().0)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn file_stem(&self) -> Option<&str> {
        self.file_name().and_then(|name| name.rsplit('.').nth(1))
    }

    pub fn file_prefix(&self) -> Option<&str> {
        self.file_name().and_then(|name| name.split('.').next())
    }

    pub fn extension(&self) -> Option<&str> {
        self.file_name().and_then(|name| name.rsplit('.').next())
    }

    pub fn join<P: AsRef<Path>>(&self, path: P) -> PathBuf {
        let mut new_path = self.to_path_buf();
        new_path.push(path);
        new_path
    }

    pub fn with_file_name(&self, file_name: &str) -> PathBuf {
        let mut new_path = self.to_path_buf();
        new_path.set_file_name(file_name);
        new_path
    }

    pub fn with_extension(&self, extension: &str) -> PathBuf {
        let mut new_path = self.to_path_buf();
        new_path.set_extension(extension);
        new_path
    }

    pub fn with_added_extension(&self, extension: &str) -> PathBuf {
        let mut new_path = self.to_path_buf();
        new_path.add_extension(extension);
        new_path
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    pub fn as_ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }
}

impl AsRef<Path> for Path {
    fn as_ref(&self) -> &Path {
        self
    }
}
impl AsRef<Path> for PathBuf {
    fn as_ref(&self) -> &Path {
        self
    }
}
impl AsRef<Path> for str {
    fn as_ref(&self) -> &Path {
        Path::new(self)
    }
}
impl AsRef<Path> for String {
    fn as_ref(&self) -> &Path {
        Path::new(self.as_str())
    }
}
impl AsRef<str> for Path {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<Path> for PathBuf {
    fn borrow(&self) -> &Path {
        self
    }
}
impl ToOwned for Path {
    type Owned = PathBuf;
    fn to_owned(&self) -> PathBuf {
        self.to_path_buf()
    }
}

impl From<&str> for PathBuf {
    fn from(s: &str) -> Self {
        Self(String::from(s))
    }
}
impl From<String> for PathBuf {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl From<&Path> for Box<Path> {
    fn from(p: &Path) -> Box<Path> {
        let boxed: Box<str> = Box::from(&p.0);
        unsafe { Box::from_raw(Box::into_raw(boxed) as *mut Path) }
    }
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl fmt::Debug for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}
