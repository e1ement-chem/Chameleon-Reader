//! Keep strings and shortcut hints together. Windows owns font selection,
//! spacing, high contrast, accelerator alignment and keyboard navigation.
use super::*;

pub(super) fn title(action: Action, label: &str, keys: &[String; KEY_COUNT]) -> Vec<u16> {
    let mut key = Action::KEYS
        .iter()
        .position(|a| *a == action)
        .map_or("", |i| keys[i].as_str());
    if action == Action::Reattach && key.is_empty() {
        key = &keys[6];
    }
    let mut caption = label.replace('&', "&&");
    if !key.is_empty() {
        caption.push('\t');
        caption.push_str(&key.replace('&', "&&"));
    }
    caption.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tray_menu_uses_native_strings_and_configured_shortcuts() {
        let mut keys: [String; KEY_COUNT] = Default::default();
        keys[6] = "Ctrl+Alt+R".into();
        for (action, label, expected) in [
            (Action::Reattach, "重吸附", "重吸附\tCtrl+Alt+R"),
            (Action::Edit, "工作台", "工作台"),
            (Action::Find, "查找 & 定位", "查找 && 定位"),
        ] {
            let line = title(action, label, &keys);
            unsafe {
                let menu = CreatePopupMenu();
                assert!(!menu.is_null());
                assert_ne!(AppendMenuW(menu, MF_STRING, 1, line.as_ptr()), 0);
                let mut buf = [0; 96];
                let n = GetMenuStringW(menu, 0, buf.as_mut_ptr(), buf.len() as i32, MF_BYPOSITION);
                assert_eq!(String::from_utf16_lossy(&buf[..n as usize]), expected);
                assert_eq!(GetMenuState(menu, 0, MF_BYPOSITION) & MF_OWNERDRAW, 0);
                DestroyMenu(menu);
            }
        }
    }
}
