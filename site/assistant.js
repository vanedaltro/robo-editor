// Plays the two conversations. Without this script, or for someone who wants less
// motion, the page shows how each of them ends.
const part = document.getElementById("assistant");
const scenes = [...part.querySelectorAll(".scene")];
const [first, second, again] = part.querySelectorAll(".who button");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
let scene = 0, step = 0, timer = 0, playing = false;

function show(at) {
  step = at;
  const here = scenes[scene], lines = here.querySelectorAll(".talk li");
  lines.forEach((l, i) => {
    l.classList.toggle("off", i >= step);
    l.classList.toggle("now", i === step - 1 && playing);
  });
  for (const e of here.querySelectorAll("[data-from], [data-to]"))
    e.classList.toggle("off", step < +(e.dataset.from ?? 0) || step >= +(e.dataset.to ?? Infinity));
  here.querySelector(".led")?.classList.toggle("blinks", step >= 9);
  here.classList.toggle("over", step >= lines.length);
  return lines;
}

function next() {
  const lines = show(step + 1);
  if (step >= lines.length) return stop();
  timer = setTimeout(next, +lines[step - 1].dataset.wait);
}

function stop() {
  clearTimeout(timer);
  playing = false;
  part.classList.remove("playing");
  again.textContent = scenes[scene].classList.contains("over") ? again.dataset.again : again.dataset.play;
}

function play() {
  if (scenes[scene].classList.contains("over")) show(0);
  playing = true;
  part.classList.add("playing");
  again.textContent = again.dataset.pause;
  timer = setTimeout(next, 300);
}

function choose(which) {
  stop();
  scene = which;
  scenes.forEach((s, i) => s.hidden = i !== scene);
  first.setAttribute("aria-pressed", scene === 0);
  second.setAttribute("aria-pressed", scene === 1);
  show(99);
  stop();
}

part.querySelector(".who").hidden = false;
choose(0);
first.onclick = () => { choose(0); if (!calm.matches) play(); };
second.onclick = () => { choose(1); if (!calm.matches) play(); };
again.onclick = () => playing ? stop() : play();
if (!calm.matches) {
  show(0);
  again.textContent = again.dataset.play;
  new IntersectionObserver(([seen], me) => {
    if (seen.isIntersecting) me.disconnect(), playing || play();
  }, { threshold: 0.35 }).observe(scenes[0]);
}
