//! Paths as a title resolves them, without the system: no symbolic links on `/data`, and `/` the
//! working directory (titles may not change it).

#![cfg_attr(not(target_vendor = "sie"), allow(dead_code))]

/// `path` made absolute against the directory `base`, or `/` (a title's working directory), its
/// `.` and `..` resolved. Without symbolic links on `/data`, that is the path the kernel sees.
pub(crate) fn absolute(base: Option<&[u8]>, path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    let starts = if path.first() == Some(&b'/') { None } else { base };
    for part in starts.into_iter().flat_map(|base| base.split(|byte| *byte == b'/')).chain(path.split(|byte| *byte == b'/')) {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    if parts.is_empty() {
        return b"/".to_vec();
    }
    let mut out = Vec::with_capacity(path.len() + base.map_or(0, <[u8]>::len) + 1);
    for part in parts {
        out.push(b'/');
        out.extend_from_slice(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::absolute;

    #[test]
    fn relative_names_join_their_directory() {
        assert_eq!(absolute(Some(b"/data/Magnitude"), b"store/hub"), b"/data/Magnitude/store/hub");
        assert_eq!(absolute(Some(b"/data/Magnitude/"), b"./logs/../cache"), b"/data/Magnitude/cache");
    }

    #[test]
    fn absolute_names_ignore_the_directory() {
        assert_eq!(absolute(Some(b"/data/Magnitude"), b"/app0/eboot.bin"), b"/app0/eboot.bin");
        assert_eq!(absolute(None, b"data//Magnitude/"), b"/data/Magnitude");
    }

    #[test]
    fn climbing_stops_at_the_root() {
        assert_eq!(absolute(Some(b"/data"), b"../../.."), b"/");
        assert_eq!(absolute(None, b""), b"/");
    }
}
