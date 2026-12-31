//! Reattach a saved window-relative rectangle without saving screenshots or titles.
use super::{Anchor, HWND, Rect, pid, visibility, window_rect};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Placement {
    pub app: String,
    class: String,
    pub area: Rect,
    original: Rect,
    #[serde(skip)]
    prior: Option<Anchor>,
}

fn class(h: HWND) -> Option<String> {
    let mut data = [0u16; 256];
    let n = unsafe { GetClassNameW(h, data.as_mut_ptr(), 256) };
    (n > 0).then(|| String::from_utf16_lossy(&data[..n as usize]))
}
fn name(h: HWND) -> Option<String> {
    // Only collect the executable basename. Browser titles can contain URLs,
    // document names and private messages and never leave the target.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid(h));
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
    }
}
impl Placement {
    pub fn from_capture(owner: Option<Anchor>, r: Rect) -> Result<Self> {
        if let Some(a) = owner {
            ensure!(a.alive(), "原窗口已关闭，请重新框选");
            let h = a.hwnd as HWND;
            let area = r.shifted(-a.original.x, -a.original.y);
            ensure!(
                area.intersect(Rect::new(0, 0, a.original.w, a.original.h)) == area,
                "请只选择同一窗口内的内容"
            );
            Ok(Self {
                app: name(h).context("无法读取目标应用名")?,
                class: class(h).context("无法识别窗口类型")?,
                area,
                original: Rect::new(0, 0, a.original.w, a.original.h),
                prior: Some(a),
            })
        } else {
            Ok(Self {
                app: "固定屏幕位置".into(),
                class: String::new(),
                area: r,
                original: super::bounds(),
                prior: None,
            })
        }
    }

    fn matches(&self, h: HWND) -> bool {
        !h.is_null()
            && pid(h) != std::process::id()
            && visibility::visible(h)
            && class(h).is_some_and(|v| v == self.class)
            && name(h).is_some_and(|v| v.eq_ignore_ascii_case(&self.app))
    }
    fn find(&self) -> Result<HWND> {
        // A warm scene has a specific window identity. Do not silently
        // bind a different document while its window is hidden/minimized.
        if let Some(a) = self.prior
            && a.alive()
        {
            let original = a.hwnd as HWND;
            ensure!(
                self.matches(original),
                "原场景窗口已最小化、隐藏或不可用，请还原原窗口或重新绑定场景"
            );
            return Ok(original);
        }
        let foreground = unsafe { GetForegroundWindow() };
        if self.matches(foreground) {
            return Ok(foreground);
        }
        let mut current = null_mut();
        let mut found = None;
        let class: Vec<_> = self.class.encode_utf16().chain([0]).collect();
        loop {
            let h = unsafe { FindWindowExW(null_mut(), current, class.as_ptr(), null()) };
            if h.is_null() || h == current {
                break;
            }
            if self.matches(h) {
                if found.is_some() {
                    bail!("有多个同类窗口，请切到目标窗口后按场景快捷键")
                }
                found = Some(h);
            }
            current = h;
        }
        found.context("找不到原应用窗口，请先打开并还原目标窗口")
    }
    pub fn window_bound(&self) -> bool {
        !self.class.is_empty()
    }
    pub fn in_foreground(&self) -> bool {
        let h = unsafe { GetForegroundWindow() };
        self.window_bound()
            && self.prior.is_none_or(|a| !a.alive() || a.hwnd as HWND == h)
            && self.matches(h)
    }
    pub fn resolve(&self) -> Result<(Rect, Option<Anchor>)> {
        self.resolve_smart(false)
    }
    pub fn resolve_smart(&self, smart: bool) -> Result<(Rect, Option<Anchor>)> {
        if self.class.is_empty() {
            ensure!(
                super::bounds() == self.original && self.area.intersect(self.original) == self.area,
                "显示器布局变化，请重新框选"
            );
            return Ok((self.area, None));
        }
        let h = self.find()?;
        let now = window_rect(h).context("无法定位场景窗口")?;
        let region = match self.project(now) {
            Ok(r) => r,
            Err(_) if smart => Rect::new(
                now.x + (now.w - self.area.w.min(now.w)) / 2,
                now.y + (now.h - self.area.h.min(now.h)) / 2,
                self.area.w.min(now.w),
                self.area.h.min(now.h),
            ),
            Err(e) => return Err(e),
        };
        let region = if smart {
            region.intersect(super::bounds())
        } else {
            region
        };
        ensure!(region.w > 3 && region.h > 3, "目标窗口不在显示区域");
        ensure!(
            region.intersect(super::bounds()) == region,
            "场景超出屏幕，请移动窗口或重新框选"
        );
        Ok((
            region,
            Some(Anchor {
                hwnd: h as _,
                pid: pid(h),
                original: now,
                dpi: unsafe { GetDpiForWindow(h) },
            }),
        ))
    }
    fn project(&self, now: Rect) -> Result<Rect> {
        let x = now.w as f64 / self.original.w.max(1) as f64;
        let y = now.h as f64 / self.original.h.max(1) as f64;
        ensure!(
            (0.5..=2.).contains(&x) && (0.5..=2.).contains(&y),
            "窗口尺寸变化较大，请重新框选"
        );
        let r = self.area;
        let p = Rect::new(
            now.x + (r.x as f64 * x).round() as i32,
            now.y + (r.y as f64 * y).round() as i32,
            (r.w as f64 * x).round() as i32,
            (r.h as f64 * y).round() as i32,
        );
        ensure!(
            p.intersect(now) == p && p.w >= 4 && p.h >= 4,
            "已保存的选区不在当前窗口内"
        );
        Ok(p)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scaled_negative_display() {
        let s = Placement {
            app: "demo".into(),
            class: "window".into(),
            prior: None,
            area: Rect::new(30, 20, 400, 160),
            original: Rect::new(0, 0, 1000, 800),
        };
        assert_eq!(
            s.project(Rect::new(-1700, 20, 1500, 1200)).unwrap(),
            Rect::new(-1655, 50, 600, 240)
        );
        assert!(s.project(Rect::new(0, 0, 300, 200)).is_err());
    }
}
