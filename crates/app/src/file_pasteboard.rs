//! Puts files on the macOS pasteboard as files (`public.file-url`), so ⌘V in Finder or
//! another app pastes the files themselves: gpui writes only text or images.

use std::path::PathBuf;

/// The paths as text, one per line: what a text editor pastes.
pub fn paths_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replaces the general pasteboard with one item per file, the first also carrying
/// [`paths_text`]. Returns false when AppKit refused the write.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)] // Objective-C messages to AppKit; see the SAFETY note.
pub fn write(paths: &[PathBuf]) -> bool {
    use objc2::msg_send;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    if paths.is_empty() {
        return false;
    }
    let (Some(pasteboard_class), Some(item_class), Some(url_class), Some(array_class)) = (
        AnyClass::get(c"NSPasteboard"),
        AnyClass::get(c"NSPasteboardItem"),
        AnyClass::get(c"NSURL"),
        AnyClass::get(c"NSMutableArray"),
    ) else {
        return false;
    };
    let ns_string = |text: &str| -> Option<Retained<AnyObject>> {
        let text = std::ffi::CString::new(text).ok()?;
        // SAFETY: `stringWithUTF8String:` takes a NUL-terminated UTF-8 C string, which lives
        // until the call returns; the result is an autoreleased NSString (or nil).
        unsafe { msg_send![AnyClass::get(c"NSString")?, stringWithUTF8String: text.as_ptr()] }
    };
    let Some(file_url_type) = ns_string("public.file-url") else {
        return false;
    };
    let Some(text_type) = ns_string("public.utf8-plain-text") else {
        return false;
    };

    // SAFETY: every message below is sent to an object of the class that declares it, with
    // arguments of the declared types (NSString/NSURL/NSArray objects, kept alive by the
    // `Retained` handles for the duration of the calls); nil results are checked. Runs on
    // the main thread, as AppKit's pasteboard expects from the UI.
    unsafe {
        let items: Retained<AnyObject> = msg_send![array_class, array];
        for (index, path) in paths.iter().enumerate() {
            let Some(path) = ns_string(&path.to_string_lossy()) else {
                return false;
            };
            let url: Option<Retained<AnyObject>> = msg_send![url_class, fileURLWithPath: &*path];
            let Some(url) = url else {
                return false;
            };
            let url_string: Option<Retained<AnyObject>> = msg_send![&*url, absoluteString];
            let Some(url_string) = url_string else {
                return false;
            };
            let item: Retained<AnyObject> = msg_send![item_class, new];
            let _: Bool = msg_send![&*item, setString: &*url_string, forType: &*file_url_type];
            if index == 0 {
                let Some(text) = ns_string(&paths_text(paths)) else {
                    return false;
                };
                let _: Bool = msg_send![&*item, setString: &*text, forType: &*text_type];
            }
            let _: () = msg_send![&*items, addObject: &*item];
        }
        let pasteboard: Option<Retained<AnyObject>> = msg_send![pasteboard_class, generalPasteboard];
        let Some(pasteboard) = pasteboard else {
            return false;
        };
        let _: isize = msg_send![&*pasteboard, clearContents];
        let written: Bool = msg_send![&*pasteboard, writeObjects: &*items];
        written.as_bool()
    }
}

#[cfg(not(target_os = "macos"))]
pub fn write(_paths: &[PathBuf]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_text_puts_one_path_per_line() {
        let paths = [PathBuf::from("/p/a.rs"), PathBuf::from("/p/dir")];
        assert_eq!(paths_text(&paths), "/p/a.rs\n/p/dir");
    }
}
