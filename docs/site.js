"use strict";
const params = new URL(location.href).searchParams;
const english = params.get("lang") === "en";
const locale = document.querySelector(".locale");
const motion = matchMedia("(prefers-reduced-motion: reduce)");
const narrow = matchMedia("(max-width: 760px)");
const text = (cn, en) => english ? en : cn;
if (english) {
  document.documentElement.lang = "en";
  document.title = "Chameleon Reader · Pick a spot. Read right there.";
  document.querySelector('meta[name="description"]').content = "An open-source Windows reader that fits your book into the layout of a page, with a floating window and font sampling.";
  for (const node of document.querySelectorAll("[data-en]")) node.textContent = node.dataset.en;
  locale.lang = "zh-CN";
}
function setLocaleLink() {
  const next = new URL(location.href);
  if (english) next.searchParams.delete("lang");
  else next.searchParams.set("lang", "en");
  locale.href = next.href;
}
window.addEventListener("hashchange", setLocaleLink);

const slider = document.querySelector("#compare");
const preview = document.querySelector(".preview");
const endpoints = document.querySelectorAll("[data-percent]");
slider.setAttribute("aria-label", text("阅读效果占比", "Book text coverage"));
let animation;
function reveal(value) {
  slider.value = Math.round(value);
  preview.style.setProperty("--cut", slider.value + "%");
  slider.setAttribute("aria-valuetext", text("换文 " + slider.value + "%", slider.value + "% book text"));
  for (const button of endpoints) button.setAttribute("aria-pressed", String(button.dataset.percent === slider.value));
}
function stop() {
  cancelAnimationFrame(animation);
}
slider.oninput = () => { stop(); reveal(slider.value); };
slider.onpointerdown = slider.onfocus = stop;
function glide(target, duration, delay = 0) {
  stop();
  if (motion.matches || (narrow.matches && preview.closest("dialog"))) return reveal(target);
  const from = Number(slider.value);
  const start = performance.now() + delay;
  function frame(t) {
    const u = Math.min(1, Math.max(0, (t - start) / duration));
    reveal(from + (target - from) * u * u * (3 - 2 * u));
    if (u < 1) animation = requestAnimationFrame(frame);
  }
  animation = requestAnimationFrame(frame);
}
for (const button of endpoints) {
  button.onclick = () => glide(Number(button.dataset.percent), 450);
}

const samples = document.querySelectorAll("[data-case]");
const before = document.querySelector("#original");
const after = document.querySelector("#replacement");
let requested;
async function compare(choice) {
  requested = choice;
  stop();
  const key = choice.dataset.case;
  const sources = ["-before", ""].map(suffix => "assets/" + key + suffix + ".webp");
  // Display the two screenshots together, even on a slow connection.
  const images = sources.map(src => {
    const image = new Image();
    image.src = src;
    return image;
  });
  try {
    await Promise.all(images.map(image => image.decode()));
  } catch {
    return;
  }
  if (requested !== choice) return;
  for (const button of samples) button.setAttribute("aria-pressed", String(button === choice));
  [before.src, after.src] = sources;
  const label = choice.textContent;
  before.alt = label + text(" 原文", " before reading");
  after.alt = label + text(" 覆盖效果", " with book text");
  reveal(0);
  if (document.activeElement !== slider) glide(100, 1800, 950);
}
for (const button of samples) button.onclick = () => compare(button);
compare(params.get("demo") === "document" ? samples[1] : samples[0]);

const choices = document.querySelector(".choices");
const demo = document.querySelector("#demo");
const play = document.querySelector("#play");
const caption = document.createElement("p");
caption.className = "mobile-about";
caption.setAttribute("aria-live", "polite");
choices.after(caption);
let current;
let playing = !motion.matches;
function show(choice) {
  current = choice;
  const name = choice.dataset.demo;
  const animated = choice.hasAttribute("data-animated");
  const active = animated && playing;
  for (const button of choices.children) button.setAttribute("aria-pressed", String(button === choice));
  caption.textContent = choice.querySelector("span").textContent;
  demo.alt = choice.querySelector("strong").textContent + text(" 演示", " example");
  demo.src = "assets/" + name + (active ? ".gif" : ".webp");
  const captionLabel = name === "free"
    ? text("实测采样与排版 · 操作示意", "Real font samples · Simulated controls")
    : text("逐行换文实测 · 操作示意", "Per-line output · Simulated controls");
  document.querySelector("#caption").textContent = animated ? captionLabel : text("软件截图", "App screenshot");
  play.hidden = !animated;
  play.title = active ? text("查看静态效果", "Show still image") : text("播放动画", "Play animation");
  play.setAttribute("aria-label", play.title);
  play.querySelector("path").setAttribute("d", active ? "M6 6h12v12H6Z" : "M8 5l10 7-10 7Z");
  setLocaleLink();
}
for (const button of choices.children) {
  button.onclick = () => {
    const url = new URL(location.href);
    url.searchParams.set("demo", button.dataset.demo);
    url.hash = "features";
    history.replaceState(null, "", url);
    show(button);
  };
}
play.onclick = () => { playing = !playing; show(current); };
motion.addEventListener("change", () => { stop(); playing = !motion.matches; show(current); });
show(Array.from(choices.children).find(el => el.dataset.demo === params.get("demo")) || choices.firstElementChild);

// Keep the actual slider, scroll state and playback controls in the enlarged view.
const zoom = document.querySelector("#zoom");
const panel = zoom.querySelector(".enlarged");
const closeButton = zoom.querySelector(".close-zoom");
function fitComparison() {
  if (narrow.matches && zoom.contains(preview)) {
    stop();
    reveal(Number(slider.value) >= 50 ? 100 : 0);
  }
}
narrow.addEventListener("change", fitComparison);
zoom.setAttribute("aria-label", text("放大查看", "Enlarged preview"));
closeButton.setAttribute("aria-label", text("关闭", "Close"));
let origin;
for (const button of document.querySelectorAll(".expand")) {
  const block = button.closest(".preview, .stage");
  button.title = block === preview ? text("放大对比", "Enlarge comparison") : text("放大演示", "Enlarge example");
  button.setAttribute("aria-label", button.title);
  button.onclick = () => {
    origin = block.parentElement;
    origin.style.height = origin.offsetHeight + "px";
    panel.append(block);
    zoom.showModal();
    fitComparison();
    panel.scrollTo(0, 0);
    block.querySelector(".lines, .frame").scrollTo(0, 0);
  };
}
closeButton.onclick = () => zoom.close();
zoom.onclick = event => {
  if (event.target !== zoom) return;
  const rect = zoom.getBoundingClientRect();
  if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom) zoom.close();
};
zoom.onclose = () => {
  origin.append(panel.firstElementChild);
  origin.style.height = "";
  origin.querySelector(".expand").focus({ preventScroll: true });
};
