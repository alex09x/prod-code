/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The functions of the traits of the standard library.

/// The methods of the traits that all modules have. An import of one is used all the same.
const OF_PRELUDE: &[(&str, &str)] = &[
    ("AsMut", "as_mut"),
    ("AsRef", "as_ref"),
    ("Clone", "clone clone_from"),
    ("Default", "default"),
    (
        "DoubleEndedIterator",
        "next_back nth_back rev rfind rfold try_rfold",
    ),
    ("ExactSizeIterator", "len"),
    ("Extend", "extend"),
    ("From", "from"),
    ("Into", "into"),
    ("IntoIterator", "into_iter"),
    (
        "Iterator",
        "all any by_ref chain cloned cmp collect copied count cycle enumerate eq filter filter_map find \
         find_map flat_map flatten fold for_each fuse ge gt inspect last le lt map map_while max max_by \
         max_by_key min min_by min_by_key ne next nth partial_cmp partition peekable position product \
         reduce rev rposition scan size_hint skip skip_while step_by sum take take_while try_fold \
         try_for_each unzip zip",
    ),
    ("Ord", "clamp cmp max min"),
    ("PartialEq", "eq ne"),
    ("PartialOrd", "ge gt le lt partial_cmp"),
];

/// The methods of the traits of the standard library that one has to import.
const METHODS: &[(&str, &str)] = &[
    ("Add", "add"),
    ("AddAssign", "add_assign"),
    ("Any", "type_id"),
    ("AsFd", "as_fd"),
    ("AsHandle", "as_handle"),
    ("AsRawFd", "as_raw_fd"),
    ("AsRawHandle", "as_raw_handle"),
    ("AsRawSocket", "as_raw_socket"),
    ("AsSocket", "as_socket"),
    (
        "AsciiExt",
        "eq_ignore_ascii_case is_ascii make_ascii_lowercase make_ascii_uppercase \
         to_ascii_lowercase to_ascii_uppercase",
    ),
    ("Binary", "fmt"),
    ("BitAnd", "bitand"),
    ("BitAndAssign", "bitand_assign"),
    ("BitOr", "bitor"),
    ("BitOrAssign", "bitor_assign"),
    ("BitXor", "bitxor"),
    ("BitXorAssign", "bitxor_assign"),
    ("Borrow", "borrow"),
    ("BorrowMut", "borrow_mut"),
    (
        "BufRead",
        "consume fill_buf has_data_left lines read_line read_until skip_until split",
    ),
    ("BuildHasher", "build_hasher hash_one"),
    (
        "ChildExt",
        "into_pidfd main_thread_handle pidfd send_signal",
    ),
    (
        "CommandExt",
        "arg0 async_pipes chroot creation_flags exec force_quotes gid groups pre_exec process_group \
         raw_arg raw_attribute setsid show_window uid",
    ),
    ("Debug", "fmt"),
    ("Deref", "deref"),
    ("DerefMut", "deref_mut"),
    ("DirBuilderExt", "mode"),
    ("DirEntryExt", "ino"),
    ("Display", "fmt"),
    ("Div", "div"),
    ("DivAssign", "div_assign"),
    ("Error", "cause description source"),
    ("ExitStatusExt", "core_dumped from_raw into_raw signal"),
    (
        "FileExt",
        "read_at read_exact_at seek_read seek_write write_all_at write_at",
    ),
    (
        "FileTypeExt",
        "is_block_device is_char_device is_fifo is_socket is_symlink_dir is_symlink_file",
    ),
    ("FromIterator", "from_iter"),
    ("FromRawFd", "from_raw_fd"),
    ("FromRawHandle", "from_raw_handle"),
    ("FromRawSocket", "from_raw_socket"),
    ("FromStr", "from_str"),
    ("Future", "poll"),
    ("GlobalAlloc", "alloc alloc_zeroed dealloc realloc"),
    ("Hash", "hash hash_slice"),
    (
        "Hasher",
        "finish write write_u16 write_u32 write_u64 write_u8 write_usize",
    ),
    ("Index", "index"),
    ("IndexMut", "index_mut"),
    ("IntoRawFd", "into_raw_fd"),
    ("IntoRawHandle", "into_raw_handle"),
    ("IntoRawSocket", "into_raw_socket"),
    ("IsTerminal", "is_terminal"),
    ("JoinHandleExt", "as_pthread_t into_pthread_t"),
    ("LowerExp", "fmt"),
    ("LowerHex", "fmt"),
    (
        "MetadataExt",
        "atime atime_nsec as_raw_stat blksize blocks change_time creation_time ctime ctime_nsec dev \
         file_attributes file_index file_size gid ino last_access_time last_write_time mode mtime \
         mtime_nsec nlink number_of_links rdev size st_atime st_blocks st_ctime st_dev st_gid \
         st_ino st_mode st_mtime st_nlink st_size st_uid uid volume_serial_number",
    ),
    ("Mul", "mul"),
    ("MulAssign", "mul_assign"),
    ("Neg", "neg"),
    ("Not", "not"),
    ("Octal", "fmt"),
    (
        "OpenOptionsExt",
        "access_mode attributes custom_flags mode security_qos_flags share_mode",
    ),
    ("OsStrExt", "as_bytes encode_wide from_bytes"),
    ("OsStringExt", "from_vec from_wide into_vec"),
    ("PermissionsExt", "from_mode mode set_mode"),
    ("Pointer", "fmt"),
    ("RangeBounds", "contains end_bound start_bound"),
    ("Product", "product"),
    (
        "Read",
        "by_ref bytes chain read read_buf read_exact read_to_end read_to_string read_vectored take",
    ),
    ("Rem", "rem"),
    ("RemAssign", "rem_assign"),
    (
        "Seek",
        "rewind seek seek_relative stream_len stream_position",
    ),
    ("Shl", "shl"),
    ("ShlAssign", "shl_assign"),
    ("Shr", "shr"),
    ("ShrAssign", "shr_assign"),
    ("Sub", "sub"),
    ("SubAssign", "sub_assign"),
    ("Sum", "sum"),
    ("Termination", "report"),
    ("ToOwned", "clone_into to_owned"),
    ("ToSocketAddrs", "to_socket_addrs"),
    ("ToString", "to_string"),
    ("TryFrom", "try_from"),
    ("TryInto", "try_into"),
    ("UpperExp", "fmt"),
    ("UpperHex", "fmt"),
    ("Wake", "wake wake_by_ref"),
    (
        "Write",
        "by_ref flush write write_all write_char write_fmt write_str write_vectored",
    ),
];

pub(super) fn is_std(path: &str) -> bool {
    let mut names = ["::std::", "::core::", "::alloc::"].iter();
    names.any(|it| path.starts_with(it))
}

/// What is known of something in another crate.
pub(in crate::move_item) enum Functions {
    /// It is a trait with these.
    Known(std::str::Split<'static, char>),
    /// It is none.
    None,
    /// Nobody here can tell.
    Unknown,
}

/// The functions of the traits in a module of the standard library, for a star over it. `None` when
/// nobody here knows them.
pub(in crate::move_item) fn functions_in(path: &str) -> Option<Vec<String>> {
    let path = path.trim_start_matches("::");
    let traits: &[&str] = match path.split_once("::")?.1 {
        "io::prelude" => &["BufRead", "Read", "Seek", "Write"],
        _ => return None,
    };
    let known = METHODS.iter().filter(|(it, _)| traits.contains(it));
    let all = known.flat_map(|(_, list)| list.split(' '));
    is_std(&format!("::{path}")).then(|| all.map(String::from).collect())
}

/// The functions of a trait that all modules have, for an import of it.
pub(in crate::move_item) fn functions_of_all(path: &str) -> Option<Vec<String>> {
    let name = path.rsplit("::").next().unwrap_or(path);
    let mut known = OF_PRELUDE
        .iter()
        .filter(|(it, _)| is_std(path) && *it == name);
    let (_, list) = known.next()?;
    Some(list.split(' ').map(String::from).collect())
}

/// The functions of what the `path` leads to, `::std::io::Write`.
pub(in crate::move_item) fn functions(path: &str) -> Functions {
    let name = path.rsplit("::").next().unwrap_or(path);
    let mut known = METHODS.iter().filter(|(it, _)| is_std(path) && *it == name);
    match known.next() {
        Some((_, list)) => Functions::Known(list.split(' ')),
        None if is_std(path) || !name.starts_with(char::is_uppercase) => Functions::None,
        None => Functions::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::{Functions, functions};

    #[test]
    fn the_standard_library_is_known() {
        for (path, expected) in [
            ("::std::io::Write", "write_all"),
            ("::core::fmt::Write", "write_str"),
            ("::std::collections::HashMap", "-"),
            ("::anyhow::Context", "?"),
            ("::serde::de", "-"),
        ] {
            let told = match functions(path) {
                Functions::Known(mut all) => all.any(|it| it == expected),
                Functions::None => expected == "-",
                Functions::Unknown => expected == "?",
            };
            assert!(told, "{path}");
        }
    }
}
