// The control loop of Solder's motor template, on a simple model of its motor.
const el = id => document.getElementById(id);
const canvas = el("curve");
const LENGTH = 2, STEP = 0.001;

function run(target, kp, ki) {
  const VOLTS = 7.4, RPM_PER_VOLT = 35, INERTIA = 0.09;
  let rpm = 0, integral = 0, power = 0, last = 0, next = 0;
  const points = [];
  for (let t = 0; t <= LENGTH; t += STEP) {
    if (t >= next) { // 50 times a second, as in the sketch
      const error = target - (last + rpm) / 2; // the encoder gives the mean speed
      integral = Math.max(-100, Math.min(100, integral + error * 0.02));
      power = Math.max(-255, Math.min(255, kp * error + ki * integral));
      last = rpm;
      next += 0.02;
    }
    rpm += (power / 255 * VOLTS * RPM_PER_VOLT - rpm) / INERTIA * STEP;
    points.push([t, rpm]);
  }
  return points;
}

function draw() {
  const [target, kp, ki] = ["target", "kp", "ki"].map(id => +el(id).value);
  el("target-v").textContent = target;
  el("kp-v").textContent = kp.toFixed(1);
  el("ki-v").textContent = ki.toFixed(1);
  const w = canvas.clientWidth, h = canvas.clientHeight, dpr = devicePixelRatio || 1;
  canvas.width = w * dpr;
  canvas.height = h * dpr;
  const c = canvas.getContext("2d");
  c.scale(dpr, dpr);
  const left = 46, right = w - 14, top = 30, bottom = h - 26, MOST = 260;
  const x = t => left + t / LENGTH * (right - left);
  const y = v => (top + bottom) / 2 - v / MOST * (bottom - top) / 2;
  c.font = "12px Mono, monospace";
  c.textBaseline = "middle";
  c.lineWidth = 1;
  for (const v of [-200, -100, 0, 100, 200]) {
    c.strokeStyle = v ? "#1b2722" : "#33443c";
    c.beginPath(); c.moveTo(left, y(v)); c.lineTo(right, y(v)); c.stroke();
    c.fillStyle = "#82958a"; c.textAlign = "right"; c.fillText(v, left - 8, y(v));
  }
  c.textAlign = "center";
  for (const t of [0.5, 1, 1.5]) c.fillText(t + " s", x(t), h - 11);
  c.strokeStyle = "#e3b062"; c.lineWidth = 2; c.setLineDash([6, 5]);
  c.beginPath(); c.moveTo(left, y(target)); c.lineTo(right, y(target)); c.stroke(); c.setLineDash([]);
  c.strokeStyle = "#6fc3e0"; c.lineWidth = 2.5; c.lineJoin = "round"; c.beginPath();
  for (const [t, v] of run(target, kp, ki)) c.lineTo(x(t), y(v));
  c.stroke();
  c.textAlign = "left";
  c.fillStyle = "#e3b062"; c.fillText("target", left + 4, 14);
  c.fillStyle = "#6fc3e0"; c.fillText("rpm", left + 66, 14);
}

for (const id of ["target", "kp", "ki"]) el(id).addEventListener("input", draw);
new ResizeObserver(draw).observe(canvas);
document.fonts?.ready.then(draw);
