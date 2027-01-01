//! Controllers of private games before anybody signs in at the PC.
//!
//! logind gives devices to whoever sits at the PC, so a host without a sign-in has none. The
//! package brings an empty group instead (`packaging/linux/45-rubylight-early-input.rules`). Only
//! an administrator can add this user to it, and only then does such a host make controllers.
//! Keyboards, mice and touch stay with Gamescope's own input either way.
use super::{boot, session::uid};
use anyhow::{Context, Result};
use std::{ffi::CStr, sync::OnceLock};

const GROUP: &CStr = c"rubylight-input";

/// The group's number, or `None` where the package's rule isn't installed.
fn group() -> Option<u32> {
    let mut buffer = vec![0u8; 64 * 1024];
    // SAFETY: the name is terminated, the record and buffer are live and sized, and the number is
    // copied before either goes.
    unsafe {
        let mut record: libc::group = std::mem::zeroed();
        let mut found = std::ptr::null_mut();
        let result = libc::getgrnam_r(
            GROUP.as_ptr(),
            &mut record,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut found,
        );
        (result == 0 && !found.is_null()).then_some(record.gr_gid)
    }
}

/// This process's groups. A new one counts from the sign-in or start after joining.
fn groups() -> Vec<u32> {
    let mut groups = vec![0 as libc::gid_t; 64 * 1024];
    // SAFETY: the list is live and has the length given.
    let count = unsafe { libc::getgroups(groups.len() as _, groups.as_mut_ptr()) };
    groups.truncate(usize::try_from(count).unwrap_or(0));
    // SAFETY: the call has no arguments and cannot fail.
    groups.push(unsafe { libc::getegid() });
    groups
}

/// Whether `path` opens for one of `groups`, whoever sits at the PC. Opening it says nothing
/// while this user does: logind then gives them access of their own, which ends with the sign-in.
fn opens_for(path: &str, groups: &[u32]) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let mut list = [0; 4096];
    let list = rustix::fs::getxattr(path, "system.posix_acl_access", &mut list[..])
        .map_or(&[][..], |length| &list[..length]);
    granted(meta.mode(), meta.gid(), list, groups)
}
/// `list` is the file's access list as the kernel stores it: a version, then a tag, the rights
/// and an id for each entry. With one, `mode` shows its limit in place of the group's rights.
fn granted(mode: u32, owner: u32, list: &[u8], groups: &[u32]) -> bool {
    const BOTH: u32 = 0o6;
    let entries: Vec<(u16, u32, u32)> = list
        .get(4..)
        .unwrap_or_default()
        .as_chunks()
        .0
        .iter()
        .map(|&[a, b, c, d, id @ ..]: &[u8; 8]| {
            let rights = u16::from_le_bytes([c, d]);
            (
                u16::from_le_bytes([a, b]),
                rights.into(),
                u32::from_le_bytes(id),
            )
        })
        .collect();
    let limit = mode >> 3;
    let allows = |rights: u32| rights & limit & BOTH == BOTH;
    mode & BOTH == BOTH
        || entries.is_empty() && groups.contains(&owner) && allows(limit)
        || entries.iter().any(|&(tag, rights, id)| match tag {
            // The file's own group, and another one by its number.
            0x04 => groups.contains(&owner) && allows(rights),
            0x08 => groups.contains(&id) && allows(rights),
            _ => false,
        })
}

/// Whether the system lists `user` in the group, which a running process doesn't notice.
fn listed(user: &str, group: u32) -> bool {
    let Ok(user) = std::ffi::CString::new(user) else {
        return false;
    };
    let mut groups = vec![0 as libc::gid_t; 64 * 1024];
    let mut count = groups.len() as libc::c_int;
    // SAFETY: the name is terminated and the list is live with the length `count` says. The group
    // passed along always comes back, so it is one that isn't asked about.
    let result =
        unsafe { libc::getgrouplist(user.as_ptr(), !group, groups.as_mut_ptr(), &mut count) };
    result >= 0 && groups[..count as usize].contains(&group)
}

/// Whether this host runs without a sign-in and its user was let in.
pub(super) fn allowed() -> bool {
    static JOINED: OnceLock<bool> = OnceLock::new();
    boot::private_only()
        && *JOINED.get_or_init(|| group().is_some_and(|group| groups().contains(&group)))
}

/// The path a virtual controller names. The package's rules give one of a host without a sign-in
/// to the group alone, so that whoever signs in at the PC meanwhile doesn't get it.
pub(crate) fn path(slot: u32) -> String {
    path_of(boot::private_only(), slot)
}
fn path_of(early: bool, slot: u32) -> String {
    format!("rubylight/input{}{slot}", if early { "-early" } else { "" })
}

pub(super) fn user() -> Result<String> {
    super::security::uid_name(uid()).context("this user has no name")
}

/// What is still missing, as the console's `EarlyControllers`.
pub(super) fn state(user: &str) -> &'static str {
    let Some(group) = group() else {
        return "package";
    };
    let groups = groups();
    let open = ["/dev/uinput", "/dev/uhid"]
        .iter()
        .all(|path| opens_for(path, &groups));
    state_of(listed(user, group), groups.contains(&group), open)
}
fn state_of(listed: bool, joined: bool, open: bool) -> &'static str {
    match (listed, joined, open) {
        (false, ..) => "group",
        (_, false, _) => "restart",
        (_, _, false) => "devices",
        _ => "ready",
    }
}

/// The command that lets `user` in, for an administrator.
pub(super) fn join(user: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let user = if !user.is_empty() && user.chars().all(plain) {
        user.to_owned()
    } else {
        format!("'{}'", user.replace('\'', r"'\''"))
    };
    format!("sudo usermod -aG {} {user}", GROUP.to_string_lossy())
}

#[test]
fn the_console_names_the_first_thing_that_is_missing() {
    assert_eq!(state_of(false, false, false), "group");
    assert_eq!(state_of(false, false, true), "group");
    assert_eq!(state_of(true, false, true), "restart");
    assert_eq!(state_of(true, true, false), "devices");
    assert_eq!(state_of(true, true, true), "ready");
    assert_eq!(join("player"), "sudo usermod -aG rubylight-input player");
    assert_eq!(
        join("a b';reboot"),
        r"sudo usermod -aG rubylight-input 'a b'\'';reboot'"
    );
}

#[test]
fn access_from_signing_in_does_not_count_before_sign_in() {
    let list = |entries: &[(u16, u16, u32)]| {
        let mut list = 2u32.to_le_bytes().to_vec();
        for (tag, rights, id) in entries {
            list.extend(tag.to_le_bytes());
            list.extend(rights.to_le_bytes());
            list.extend(id.to_le_bytes());
        }
        list
    };
    let none = u32::MAX;
    // The user at the PC, with what the file's group gets, and the limit `mode` then shows.
    let seat = |group| {
        list(&[
            (1, 6, none),
            (2, 6, 1000),
            (4, group, none),
            (0x10, 6, none),
            (0x20, 0, none),
        ])
    };
    const OURS: u32 = 970;
    const INPUT: u32 = 995;
    let mine = [1000, OURS];
    assert!(granted(0o660, OURS, &[], &mine));
    assert!(granted(0o660, OURS, &seat(6), &mine));
    // A rule of the player's own gives it to a group they aren't in, or none does.
    assert!(!granted(0o660, INPUT, &seat(6), &mine));
    assert!(!granted(0o660, 0, &seat(0), &[0, 1000, OURS]));
    assert!(!granted(0o600, OURS, &[], &mine));
    // Another group of theirs opens it as well, and so does an entry for one.
    assert!(granted(0o660, INPUT, &seat(6), &[1000, OURS, INPUT]));
    let entry = list(&[(4, 0, none), (8, 6, OURS), (0x10, 6, none)]);
    assert!(granted(0o660, 0, &entry, &mine));
    assert!(!granted(0o640, 0, &entry, &mine));
    assert!(granted(0o666, 0, &[], &mine));
}

#[test]
fn the_packages_rules_know_the_controllers_of_a_host_without_a_sign_in() {
    let file = |name: &str| {
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../packaging/linux/");
        std::fs::read_to_string(format!("{folder}{name}")).unwrap()
    };
    let rules = file("71-rubylight-early-controllers.rules");
    let named = path_of(true, 3);
    let prefix = named.trim_end_matches('3');
    assert!(rules.contains(&format!("ATTRS{{phys}}==\"{prefix}*\"")));
    assert!(rules.contains(&format!("HID_PHYS={prefix}*")));
    // A desktop's controllers stay logind's, and both are known as Rubylight's own.
    assert!(!path_of(false, 3).starts_with(prefix));
    for path in [named.as_str(), &path_of(false, 3)] {
        assert!(path.starts_with("rubylight/input"));
    }
    let group = GROUP.to_str().unwrap();
    assert!(file("sysusers.conf").contains(&format!("\ng {group} -\n")));
    for rules in [rules, file("45-rubylight-early-input.rules")] {
        assert!(rules.contains(&format!("GROUP=\"{group}\", MODE=\"0660\"")));
    }
}
