//! DPI-aware workbench surfaces. The on-screen reader uses the original
//! bitmaps through Win32 and never consumes a scaled workbench texture.
use super::*;
use image::imageops::FilterType;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel},
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Plan {
    crop: model::Rect,
    width: u32,
    height: u32,
}
impl Plan {
    fn for_view(
        sheet: Rect,
        viewport: Rect,
        dims: (u32, u32),
        ppp: f32,
        limit: u32,
    ) -> Option<Self> {
        let visible = sheet.intersect(viewport);
        if !visible.is_positive() || !sheet.is_positive() || dims.0 == 0 || dims.1 == 0 {
            return None;
        }
        // Preserve the original samples, including regions of images larger
        // than the GPU's maximum texture side. Two outside pixels supply
        // boundary taps for an antialiased pan instead of scaling a thumbnail.
        let sx = sheet.width() * ppp / dims.0 as f32;
        let sy = sheet.height() * ppp / dims.1 as f32;
        let left = (((visible.left() - sheet.left()) * ppp / sx).floor() as i32 - 3).max(0);
        let top = (((visible.top() - sheet.top()) * ppp / sy).floor() as i32 - 3).max(0);
        let right =
            (((visible.right() - sheet.left()) * ppp / sx).ceil() as i32 + 3).min(dims.0 as i32);
        let bottom =
            (((visible.bottom() - sheet.top()) * ppp / sy).ceil() as i32 + 3).min(dims.1 as i32);
        let crop = model::Rect::new(left, top, right - left, bottom - top);
        if crop.w <= 0 || crop.h <= 0 {
            return None;
        }
        let w = (crop.w as f32 * sx).round().max(1.) as u32;
        let h = (crop.h as f32 * sy).round().max(1.) as u32;
        if w > limit || h > limit || w as u64 * h as u64 > 16_777_216 {
            return None;
        }
        Some(Self {
            crop,
            width: w,
            height: h,
        })
    }
    fn project(self, sheet: Rect, dims: (u32, u32), ppp: f32) -> Rect {
        let delta = vec2(
            self.crop.x as f32 * sheet.width() / dims.0 as f32,
            self.crop.y as f32 * sheet.height() / dims.1 as f32,
        );
        let origin = ((sheet.min + delta).to_vec2() * ppp).round().to_pos2() / ppp;
        Rect::from_min_size(origin, vec2(self.width as f32, self.height as f32) / ppp)
    }
    fn sample(self, source: &RgbImage) -> ColorImage {
        let clip = image::imageops::crop_imm(
            source,
            self.crop.x as u32,
            self.crop.y as u32,
            self.crop.w as u32,
            self.crop.h as u32,
        );
        if self.crop.w == self.width as i32 && self.crop.h == self.height as i32 {
            return im(&clip.to_image());
        }
        let filter = if self.width < self.crop.w as u32 {
            FilterType::Lanczos3
        } else if self.width >= self.crop.w as u32 * 5 {
            FilterType::Nearest
        } else {
            FilterType::CatmullRom
        };
        let mut image = image::imageops::resize(&*clip, self.width, self.height, filter);
        // Lanczos and cubic kernels have negative lobes. A light grey page
        // can acquire bright or coloured halos even when the original
        // coverage and the subsequent 1:1 texture upload are exact. Keep the
        // sharp reconstruction, bounded to the *local* stroke and paper.
        if filter != FilterType::Nearest {
            self.limit_ringing(source, &mut image);
        }
        im(&image)
    }

    fn limit_ringing(self, source: &RgbImage, image: &mut RgbImage) {
        // At reduction each target pixel covers a whole source interval.
        // At enlargement use the two source centres straddling the sample.
        let taps = |index: u32, input: i32, output: u32| {
            let i = u64::from(index);
            let n = input as u64;
            let d = u64::from(output);
            let (a, b) = if n >= d {
                (i * n / d, ((i + 1) * n).div_ceil(d))
            } else {
                let mid = (2 * i + 1) * n;
                (mid.saturating_sub(d) / (2 * d), (mid + d) / (2 * d) + 1)
            };
            (a as u32, b.min(n) as u32)
        };
        let left = self.crop.x as u32;
        let top = self.crop.y as u32;
        let columns: Vec<_> = (0..self.width)
            .map(|x| taps(x, self.crop.w, self.width))
            .collect();
        for (y, row) in image.rows_mut().enumerate() {
            let (y0, y1) = taps(y as u32, self.crop.h, self.height);
            for (p, &(x0, x1)) in row.zip(&columns) {
                let mut lo = [u8::MAX; 3];
                let mut hi = [0u8; 3];
                for v in top + y0..top + y1 {
                    for u in left + x0..left + x1 {
                        let rgb = source[(u, v)].0;
                        for k in 0..3 {
                            lo[k] = lo[k].min(rgb[k]);
                            hi[k] = hi[k].max(rgb[k]);
                        }
                    }
                }
                for k in 0..3 {
                    p[k] = p[k].clamp(lo[k], hi[k]);
                }
            }
        }
    }
}

struct Layer {
    pixels: Arc<RgbImage>,
    quick: TextureHandle,
    detail: Option<(Plan, TextureHandle)>,
}

impl Layer {
    fn new(ctx: &Context, pixels: RgbImage) -> Self {
        let limit = ctx.input(|i| i.max_texture_side) as u32;
        let long = pixels.width().max(pixels.height());
        let thumb = if long > limit {
            let scale = limit as f64 / long as f64;
            im(&image::imageops::thumbnail(
                &pixels,
                (pixels.width() as f64 * scale).round().max(1.) as u32,
                (pixels.height() as f64 * scale).round().max(1.) as u32,
            ))
        } else {
            im(&pixels)
        };
        let quick = ctx.load_texture("working-frame", thumb, TextureOptions::LINEAR);
        Self {
            pixels: Arc::new(pixels),
            quick,
            detail: None,
        }
    }
}

struct Output {
    generation: u64,
    key: Plan,
    first: ColorImage,
}

struct Request {
    generation: u64,
    key: Plan,
    current: Arc<RgbImage>,
    reply: SyncSender<Output>,
}

// One lazy worker per workbench. Starting a native thread for every settled
// preview significantly increases the process memory high-water mark on
// Windows, even when all Rust image buffers have been dropped.
type Worker = (SyncSender<Request>, JoinHandle<()>);

fn start_worker(generation: Arc<AtomicU64>) -> std::io::Result<Worker> {
    let (tx, rx) = sync_channel::<Request>(1);
    let handle = std::thread::Builder::new()
        .name("chameleon-preview".into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                let stale = || generation.load(Ordering::Acquire) != job.generation;
                if stale() {
                    continue;
                }
                let first = job.key.sample(&job.current);
                if stale() {
                    continue;
                }
                // Never wait for the UI, including during teardown.
                let _ = job.reply.try_send(Output {
                    generation: job.generation,
                    key: job.key,
                    first,
                });
            }
        })?;
    Ok((tx, handle))
}

#[derive(Default)]
pub(super) struct Surface {
    frame: Option<Layer>,
    task: Option<Receiver<Output>>,
    worker: Option<Worker>,
    generation: Arc<AtomicU64>,
    target: Option<(Plan, Instant)>,
}
impl Drop for Surface {
    fn drop(&mut self) {
        self.invalidate();
        if let Some((tx, thread)) = self.worker.take() {
            drop(tx);
            let _ = thread.join();
        }
    }
}
impl Surface {
    fn invalidate(&mut self) {
        self.generation.fetch_add(1, Ordering::Release);
        // Release any completed old frame even if a different panel is open.
        self.task = None;
        self.target = None;
    }
    pub fn load(&mut self, ctx: &Context, pixels: RgbImage) {
        // A repeat render (e.g. when only a segment boundary changed)
        // must not briefly replace a settled high-DPI image with its thumbnail.
        if self
            .frame
            .as_ref()
            .is_some_and(|f| f.pixels.as_ref() == &pixels)
        {
            return;
        }
        self.invalidate();
        self.frame = Some(Layer::new(ctx, pixels));
    }
    pub fn reset(&mut self) {
        self.invalidate();
        self.frame = None;
    }
    pub fn ready(&self) -> bool {
        self.frame.is_some()
    }
    fn accept(&mut self, ctx: &Context) {
        if let Some(task) = &self.task {
            match task.try_recv() {
                Ok(out) => {
                    self.task = None;
                    if out.generation == self.generation.load(Ordering::Acquire)
                        && let Some(current) = &mut self.frame
                    {
                        current.detail = Some((
                            out.key,
                            ctx.load_texture("native-preview", out.first, TextureOptions::NEAREST),
                        ));
                    }
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(20)),
                Err(TryRecvError::Disconnected) => self.task = None,
            }
        }
    }
    pub fn draw(&mut self, p: &Painter, sheet: Rect, viewport: Rect) {
        let ctx = p.ctx();
        self.accept(ctx);
        let Some(layer) = &self.frame else { return };
        let dims = layer.pixels.dimensions();
        let ppp = ctx.pixels_per_point();
        let limit = ctx.input(|i| i.max_texture_side) as u32;
        let plan = Plan::for_view(sheet, viewport, dims, ppp, limit);
        let native = (sheet.width() * ppp - dims.0 as f32).abs() < 0.02
            && (sheet.height() * ppp - dims.1 as f32).abs() < 0.02
            && dims.0.max(dims.1) <= limit;
        let done = |l: &Layer| l.detail.as_ref().is_some_and(|(k, _)| Some(*k) == plan);
        let detail = done(layer);
        if let Some(key) = plan
            && !native
            && !detail
            && self.task.is_none()
        {
            let now = Instant::now();
            if self.target.is_none_or(|(prev, _)| prev != key) {
                self.target = Some((key, now));
            }
            let settled = self.target.is_some_and(|(_, changed)| {
                now.duration_since(changed) >= Duration::from_millis(45)
            });
            if settled {
                if self.worker.is_none() {
                    self.worker = start_worker(self.generation.clone()).ok();
                }
                if let Some((queue, _)) = &self.worker {
                    let (reply, rx) = sync_channel(1);
                    let job = Request {
                        generation: self.generation.load(Ordering::Acquire),
                        key,
                        current: layer.pixels.clone(),
                        reply,
                    };
                    match queue.try_send(job) {
                        Ok(()) => self.task = Some(rx),
                        // A previous generation is draining. Retry on the next
                        // repaint instead of waiting or queuing more images.
                        Err(TrySendError::Full(_)) => {}
                        Err(TrySendError::Disconnected(_)) => self.worker = None,
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(20));
        }
        let paint = |layer: &Layer, clip: Rect| {
            if !clip.is_positive() {
                return;
            }
            let (id, rect) = if detail
                && !native
                && let Some((key, t)) = &layer.detail
            {
                (t.id(), key.project(sheet, dims, ppp))
            } else {
                (layer.quick.id(), sheet)
            };
            p.with_clip_rect(clip).image(
                id,
                rect,
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        };
        paint(layer, viewport);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resampler_reuses_thread_and_rejects_stale_frames() {
        let ctx = Context::default();
        let mut surface = Surface::default();
        let image = |n| RgbImage::from_pixel(24, 12, image::Rgb([n; 3]));
        let key = Plan {
            crop: model::Rect::new(0, 0, 24, 12),
            width: 48,
            height: 24,
        };
        let wait = Duration::from_secs(3);
        let weak = Arc::downgrade(&surface.generation);
        surface.worker = Some(start_worker(surface.generation.clone()).unwrap());
        let submit = |s: &Surface, generation, n| {
            let (reply, rx) = sync_channel(1);
            s.worker
                .as_ref()
                .unwrap()
                .0
                .send(Request {
                    generation,
                    key,
                    current: Arc::new(image(n)),
                    reply,
                })
                .unwrap();
            rx
        };
        let id = surface.worker.as_ref().unwrap().1.thread().id();
        surface.load(&ctx, image(31));
        let old = surface.generation.load(Ordering::Acquire);
        let previous = submit(&surface, old, 31).recv_timeout(wait).unwrap();
        assert_eq!(previous.first[(0, 0)].r(), 31);
        surface.task = Some(submit(&surface, old, 32));
        surface.reset();
        assert!(surface.task.is_none() && surface.frame.is_none());
        surface.load(&ctx, image(99));
        // Even a completed frame delivered late must never reach the GPU.
        let (send, late) = sync_channel(1);
        send.send(previous).unwrap();
        surface.task = Some(late);
        surface.accept(&ctx);
        assert!(surface.frame.as_ref().unwrap().detail.is_none());
        assert!(matches!(
            submit(&surface, old, 33).recv_timeout(wait),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        for n in 100..=120 {
            surface.load(&ctx, image(n));
            let fresh = surface.generation.load(Ordering::Acquire);
            let out = submit(&surface, fresh, n).recv_timeout(wait).unwrap();
            assert_eq!(out.first[(0, 0)].r(), n);
            assert_eq!(id, surface.worker.as_ref().unwrap().1.thread().id());
        }
        drop(surface);
        assert!(weak.upgrade().is_none(), "worker survived surface shutdown");
    }

    #[test]
    fn an_identical_frame_keeps_the_native_texture_and_sampling_task() {
        let ctx = Context::default();
        let mut surface = Surface::default();
        let color = RgbImage::from_pixel(77, 12, image::Rgb([22, 33, 44]));
        surface.load(&ctx, color.clone());
        let key = surface.frame.as_ref().unwrap().quick.id();
        let stamp = surface.generation.load(Ordering::Acquire);
        for _ in 0..60 {
            surface.load(&ctx, color.clone())
        }
        assert_eq!(surface.generation.load(Ordering::Acquire), stamp);
        assert_eq!(surface.frame.as_ref().unwrap().quick.id(), key);
        let mut different = color;
        different.put_pixel(2, 2, image::Rgb([23, 33, 44]));
        surface.load(&ctx, different);
        assert_ne!(surface.generation.load(Ordering::Acquire), stamp);
    }
    #[test]
    fn fractional_preview_does_not_add_colour_ringing_or_bleed_from_outside() {
        let mut src = RgbImage::from_pixel(48, 34, image::Rgb([255, 0, 185]));
        for y in 2..32 {
            for x in 4..44 {
                src[(x, y)] = image::Rgb(if x < 20 {
                    [31, 42, 53]
                } else {
                    [211, 229, 239]
                });
            }
        }
        for width in [30, 40, 44, 50, 60, 200] {
            let plan = Plan {
                crop: model::Rect::new(4, 2, 40, 30),
                width,
                height: width * 3 / 4,
            };
            let output = plan.sample(&src);
            for p in output.pixels {
                assert!((31..=211).contains(&p.r()));
                assert!((42..=229).contains(&p.g()));
                assert!((53..=239).contains(&p.b()));
            }
        }
    }

    #[test]
    fn native_sample_has_no_interpolation_or_fractional_offset() {
        let src = RgbImage::from_fn(5023, 80, |x, y| {
            image::Rgb([(x % 251) as u8, (y * 3) as u8, 7])
        });
        for dpi in [1., 1.0625, 1.25, 1.5, 2.] {
            let sheet = rect(
                -2300. / dpi,
                20. / dpi,
                src.width() as f32 / dpi,
                src.height() as f32 / dpi,
            );
            let plan = Plan::for_view(
                sheet,
                rect(0., 0., 660., 125.),
                src.dimensions(),
                dpi,
                1024 * 2,
            )
            .unwrap();
            assert_eq!(plan.width, plan.crop.w as u32);
            let image = plan.sample(&src);
            let rgb = src.get_pixel(plan.crop.x as u32, 0);
            assert_eq!(&image.pixels[0].to_array()[..3], &rgb.0);
            assert!(
                ((plan.project(sheet, src.dimensions(), dpi).left() * dpi).round()
                    - plan.crop.x as f32
                    + 2300.)
                    .abs()
                    < 0.01
            );
        }
    }
}
