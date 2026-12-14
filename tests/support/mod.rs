use std::ffi::OsString;

#[allow(dead_code)]
pub fn symlink_fixture_available(result: std::io::Result<()>, case: &str) -> bool {
    match result {
        Ok(()) => true,
        Err(error) if std::env::var_os("REMOVE_EXCEPT_REQUIRE_SYMLINK_TESTS").is_some() => {
            panic!("{case}: symbolic-link fixture is required: {error}")
        }
        Err(error) => {
            eprintln!("Skipping {case}: symbolic-link fixture unavailable: {error}");
            false
        }
    }
}

pub fn non_unicode_name(byte: u8) -> OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec([b"bad-".as_slice(), &[byte], b".txt"].concat())
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let mut name: Vec<u16> = "bad-".encode_utf16().collect();
        name.push(0xd800 + u16::from(byte));
        name.extend(".txt".encode_utf16());
        OsString::from_wide(&name)
    }
}
