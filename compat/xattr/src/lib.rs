// zed-async-tar 0.5.0-zed calls xattr::set via the old 0.2 dependency.
// Delegate to the maintained API which handles Linux ENODATA on modern libc.
pub use xattr_current::*;
