"use strict";
const english = new URL(location.href).searchParams.get("lang") === "en";
const locale = document.querySelector(".locale");
const motion = matchMedia("(prefers-reduced-motion: reduce)");
if (english) {
  document.documentElement.lang = "en";
  document.title = "Chameleon Reader · Pick a spot. Read right there.";
  document.querySelector('meta[name="description"]').content = "An open-source Windows reader that fits your book into the layout of a page, with a floating window and font sampling.";
  for (const node of document.querySelectorAll("[data-en]")) node.textContent = node.dataset.en;
  locale.lang = "zh-CN";
}
function setLocaleLink() {
  locale.href = (english ? location.pathname : "?lang=en") + location.hash;
}
setLocaleLink();
window.addEventListener("hashchange", setLocaleLink);

const slider = document.querySelector("#compare");
const preview = document.querySelector(".preview");
if (english) slider.setAttribute("aria-label", "Book text coverage");
let animation = 0;
function reveal(value) {
  slider.value = Math.round(value);
  preview.style.setProperty("--cut", slider.value + "%");
}
function stop() {
  cancelAnimationFrame(animation);
}
slider.oninput = () => { stop(); reveal(slider.value); };
slider.onpointerdown = slider.onfocus = stop;
function glide(target, duration, delay = 0) {
  stop();
  if (motion.matches) return reveal(target);
  const from = Number(slider.value);
  const start = performance.now() + delay;
  function frame(t) {
    const u = Math.min(1, Math.max(0, (t - start) / duration));
    reveal(from + (target - from) * u * u * (3 - 2 * u));
    if (u < 1) animation = requestAnimationFrame(frame);
  }
  animation = requestAnimationFrame(frame);
}
for (const button of document.querySelectorAll("[data-percent]")) {
  button.onclick = () => glide(Number(button.dataset.percent), 450);
}
reveal(0);
glide(100, 1950, 780);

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
  const animated = name === "chameleon" || name === "free";
  const active = animated && playing;
  for (const button of choices.querySelectorAll("button")) {
    button.setAttribute("aria-pressed", String(button === choice));
  }
  caption.textContent = choice.querySelector("span").textContent;
  demo.alt = choice.querySelector("strong").textContent;
  demo.src = "assets/" + name + (active ? ".gif" : ".webp");
  play.hidden = !animated;
  play.setAttribute("aria-label", english ? (active ? "Pause animation" : "Play animation") : (active ? "暂停动画" : "播放动画"));
  play.querySelector("path").setAttribute("d", active ? "M9 6v12m6-12v12" : "M8 5l10 7-10 7Z");
}
for (const button of choices.querySelectorAll("button")) button.onclick = () => show(button);
play.onclick = () => { playing = !playing; show(current); };
motion.addEventListener("change", () => { stop(); playing = !motion.matches; show(current); });
show(choices.querySelector("button"));
