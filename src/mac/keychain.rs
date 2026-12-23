//! Secrets in the login keychain, as generic passwords: service "SimpleEditor", account = the name the
//! Windows build uses as its Credential Manager target ("SimpleEditor/assistant", ...).

use objc2_core_foundation::{kCFBooleanTrue, CFData, CFDictionary, CFRetained, CFString, CFType};
use objc2_security::{
    errSecItemNotFound, errSecSuccess, kSecAttrAccount, kSecAttrLabel, kSecAttrService, kSecClass, kSecClassGenericPassword, kSecReturnData, kSecValueData,
    SecCopyErrorMessageString, SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate,
};
use std::ptr::NonNull;

type Dict = CFRetained<CFDictionary<CFString, CFType>>;

/// The app's items, or - a scratch profile (automation, a test) - ones of its own: such a run must never read
/// the user's keys, nor make macOS ask for them.
fn service() -> &'static str {
    if cfg!(test) {
        "SimpleEditor-test"
    } else if std::env::var_os("APPDATA").is_some() {
        "SimpleEditor-scratch"
    } else {
        "SimpleEditor"
    }
}

/// The query for `account`'s item, with `more` of its attributes.
fn item(account: &str, more: &[(&CFString, &CFType)]) -> Dict {
    let (service, account) = (CFString::from_str(service()), CFString::from_str(account));
    // SAFETY: the framework's own constants
    let (class, generic, svc, acc) = unsafe { (kSecClass, kSecClassGenericPassword, kSecAttrService, kSecAttrAccount) };
    let mut k: Vec<&CFString> = vec![class, svc, acc];
    let mut v: Vec<&CFType> = vec![generic.as_ref(), service.as_ref(), account.as_ref()];
    for (a, b) in more {
        k.push(a);
        v.push(b);
    }
    CFDictionary::from_slices(&k, &v)
}

/// Is there an item for `account`? Asks for nothing in it, so macOS never asks the user (after an update it
/// may, once, before it lets the new version read a key).
pub fn exists(account: &str) -> bool {
    // SAFETY: a well-formed query; no result is asked for
    unsafe { SecItemCopyMatching(item(account, &[]).as_opaque(), std::ptr::null_mut()) == errSecSuccess }
}

pub fn load(account: &str) -> Option<String> {
    let mut out: *const CFType = std::ptr::null();
    // SAFETY: a well-formed query; the +1 result is owned by the CFRetained
    let data = unsafe {
        let q = item(account, &[(kSecReturnData, kCFBooleanTrue?.as_ref())]);
        if SecItemCopyMatching(q.as_opaque(), &mut out) != errSecSuccess {
            return None;
        }
        CFRetained::from_raw(NonNull::new(out.cast_mut())?)
    };
    String::from_utf8(data.downcast::<CFData>().ok()?.to_vec()).ok().filter(|s| !s.trim().is_empty())
}

pub fn save(account: &str, secret: &str) -> Result<(), String> {
    let data = CFData::from_bytes(secret.as_bytes());
    // SAFETY: well-formed queries, nothing returned
    let r = unsafe {
        let value: (&CFString, &CFType) = (kSecValueData, data.as_ref());
        let change = CFDictionary::<CFString, CFType>::from_slices(&[value.0], &[value.1]);
        match SecItemUpdate(item(account, &[]).as_opaque(), change.as_opaque()) {
            r if r == errSecItemNotFound => {
                let label = CFString::from_str("Simple Editor API key"); // (its name in Keychain Access)
                SecItemAdd(item(account, &[value, (kSecAttrLabel, label.as_ref())]).as_opaque(), std::ptr::null_mut())
            }
            r => r,
        }
    };
    if r == errSecSuccess {
        return Ok(());
    }
    // SAFETY: the reserved argument is null, as documented
    let why = unsafe { SecCopyErrorMessageString(r, std::ptr::null_mut()) };
    Err(why.map_or_else(|| format!("keychain error {r}"), |w| w.to_string()))
}

pub fn delete(account: &str) {
    // SAFETY: a well-formed query
    let _ = unsafe { SecItemDelete(item(account, &[]).as_opaque()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Under a service of its own, made and read by this same process: macOS has nothing to ask the user.
    #[test]
    fn a_secret_is_saved_changed_found_and_deleted() {
        let account = format!("SimpleEditor/test-{}", std::process::id());
        struct Gone<'a>(&'a str);
        impl Drop for Gone<'_> {
            fn drop(&mut self) {
                delete(self.0);
            }
        }
        let _gone = Gone(&account);
        assert!(!exists(&account) && load(&account).is_none());
        if let Err(e) = save(&account, "sk-one") {
            eprintln!("skipped: no login keychain here ({e})");
            return;
        }
        assert!(exists(&account));
        assert_eq!(load(&account).as_deref(), Some("sk-one"));
        save(&account, "sk-zw\u{f6}lf").unwrap();
        assert_eq!(load(&account).as_deref(), Some("sk-zw\u{f6}lf"));
        delete(&account);
        assert!(!exists(&account) && load(&account).is_none());
    }
}
