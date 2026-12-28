import * as THREE from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';

const DATA = new URL(new URLSearchParams(location.search).get('data') ?? '../converted/', location.href);
const TABS = [['models', 'Models'], ['arenas', 'Arenas'], ['music', 'Music'], ['sfx', 'SFX'], ['vfx', 'VFX'], ['images', '2D'], ['video', 'Video']];
const $ = s => document.querySelector(s);
const el = (tag, props = {}, ...kids) => {
  const e = Object.assign(document.createElement(tag), props);
  e.append(...kids.filter(k => k != null));
  return e;
};
const url = f => new URL(f, DATA).href;
const clock = s => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
const say = t => { $('#status').textContent = t; };
const cache = {};
let tab, items = [], current;

async function manifest(name) {
  return cache[name] ??= await fetch(url(`${name}.json`)).then(r => {
    if (!r.ok) throw Error(`${name}.json was not found in ${DATA.pathname}. Run the converter first.`);
    return r.json();
  });
}

// ---------- 3D stage ----------
const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true });
$('#view3d').append(renderer.domElement);
const scene = new THREE.Scene();
const camera = new THREE.PerspectiveCamera(45, 1, 0.02, 1000);
const orbit = new OrbitControls(camera, renderer.domElement);
orbit.enableDamping = true;
const key = new THREE.DirectionalLight(0xfff2e2, 2.2);
key.position.set(2, 4, 5);
const grid = new THREE.GridHelper(10, 20, 0x6d6258, 0x3a3530);
scene.add(new THREE.HemisphereLight(0xffffff, 0x8a7f78, 1.9), key, grid);
const loader = new GLTFLoader();
let model, mixer, action, skeleton, sim, speed = 1;

new ResizeObserver(([e]) => {
  const { width, height } = e.contentRect;
  if (!width || !height) return;
  renderer.setPixelRatio(devicePixelRatio);
  renderer.setSize(width, height);
  camera.aspect = width / height;
  camera.updateProjectionMatrix();
}).observe($('#view3d'));

let last = 0;
renderer.setAnimationLoop(now => {
  const dt = Math.min((now - last) / 1000, 0.1);
  last = now;
  if ($('#view3d').hidden) return;
  mixer?.update(dt * speed);
  sim?.step(dt * speed);
  if (action && !action.paused) {
    const s = $('#scrub');
    if (s) s.value = action.time;
  }
  orbit.update();
  renderer.render(scene, camera);
});

function clear3d() {
  mixer?.stopAllAction();
  sim?.dispose();
  for (const o of [model, skeleton]) if (o) {
    scene.remove(o);
    o.traverse(m => {
      m.geometry?.dispose();
      for (const x of [m.material ?? []].flat()) { x.map?.dispose(); x.dispose(); }
    });
  }
  scene.background = null;
  model = mixer = action = skeleton = sim = undefined;
}

function look(center, distance, height = 0) {
  orbit.target.copy(center);
  camera.position.copy(center).add(new THREE.Vector3(distance * 0.35, height, distance));
}

async function showModel(item) {
  clear3d();
  say(`Loading ${item.name}…`);
  const gltf = await loader.loadAsync(url(item.file), e => e.total && say(`Loading ${item.name}… ${Math.round(e.loaded / e.total * 100)}%`));
  if (current !== item) return;
  model = gltf.scene;
  model.traverse(o => { if (o.isMesh) o.frustumCulled = false; });
  scene.add(model);
  mixer = new THREE.AnimationMixer(model);
  const arena = tab === 'arenas';
  grid.visible = item.group === 'Fighters' || item.group === 'Props';
  const looks = item.costumes?.map(n => { let r; model.traverse(o => { if (o.userData.name === n || o.name === n) r ??= o; }); return r; }) ?? [];
  const wear = i => looks.forEach((l, k) => { if (l) l.visible = k === i; });
  wear(0);
  if (arena) {
    model.updateMatrixWorld(true);
    look(new THREE.Vector3(0, 1.2, 0), 9, 2.5);
    // small rooms: stay on the inner side of the wall
    const back = camera.position.clone().sub(orbit.target), far = back.length();
    const wall = new THREE.Raycaster(orbit.target, back.normalize(), 1, far).intersectObject(model)[0];
    if (wall) camera.position.copy(orbit.target).addScaledVector(back, wall.distance * 0.9);
  }
  else {
    model.updateMatrixWorld(true);
    const box = new THREE.Box3().setFromObject(looks[0] ?? model);
    if (!box.isEmpty()) look(box.getCenter(new THREE.Vector3()), Math.max(0.3, box.getSize(new THREE.Vector3()).length()) * 1.35);
  }
  say('');
  modelPanel(item, gltf.animations, looks, wear);
}

function play(clip) {
  action?.stop();
  action = mixer.clipAction(clip).reset().play();
  const s = $('#scrub');
  s.max = clip.duration;
  s.disabled = false;
  $('#pause').textContent = 'Pause';
}

function modelPanel(item, clips, looks, wear) {
  const p = $('#panel');
  const check = (label, on) => el('label', {}, el('input', { type: 'checkbox', onchange: e => on(e.target.checked) }), ` ${label}`);
  p.replaceChildren(...[
    el('h2', { textContent: item.title || item.name }),
    el('div', {}, el('a', { href: url(item.file), download: '', textContent: item.file.split('/').pop() })),
    looks.length ? el('h3', { textContent: 'Costume' }) : null,
    looks.length ? el('select', { ariaLabel: 'Costume', onchange: e => wear(e.target.selectedIndex) }, ...item.costumes.map(c => new Option(c))) : null,
    el('div', { className: 'row' },
      check('Wireframe', on => model.traverse(o => { if (o.isMesh) [o.material].flat().forEach(m => { m.wireframe = on; }); })),
      check('Skeleton', on => { if (skeleton) scene.remove(skeleton); skeleton = on ? new THREE.SkeletonHelper(model) : undefined; if (on) scene.add(skeleton); })),
    el('h3', { textContent: `Animations (${clips.length})` })].filter(Boolean));
  if (!clips.length) return p.append('This model has no animations.');
  const list = el('ul');
  const fill = q => list.replaceChildren(...clips.filter(c => c.name.toLowerCase().includes(q)).map(c => el('li', {}, el('button', {
    onclick: e => { list.querySelector('[aria-current]')?.removeAttribute('aria-current'); e.currentTarget.setAttribute('aria-current', 'true'); play(c); },
  }, c.name, el('small', { textContent: `${c.duration.toFixed(1)} s` })))));
  const pace = el('small', { textContent: '1×' });
  speed = 1;
  p.append(
    el('div', { className: 'row' },
      el('button', { id: 'pause', textContent: 'Pause', onclick: e => { if (!action) return; action.paused = !action.paused; e.target.textContent = action.paused ? 'Play' : 'Pause'; } }),
      el('input', { id: 'scrub', type: 'range', min: 0, max: 1, step: 0.001, value: 0, disabled: true, ariaLabel: 'Position', oninput: e => { action.paused = true; action.time = +e.target.value; $('#pause').textContent = 'Play'; } })),
    el('label', { className: 'row' }, 'Speed', el('input', { type: 'range', min: 0.1, max: 2, step: 0.1, value: 1, oninput: e => { speed = +e.target.value; pace.textContent = `${speed}×`; } }), pace),
    el('input', { type: 'search', placeholder: 'Filter animations', ariaLabel: 'Filter animations', oninput: e => fill(e.target.value.toLowerCase()) }),
    list);
  fill('');
  if (tab !== 'arenas') list.querySelector('button')?.click(); // arena clips mostly show objects breaking
}

// ---------- effects ----------
/** Approximate replay of the game's particle table: rates per second, times in 60 Hz frames, lengths in cm. */
class Effect {
  constructor(name, table) {
    this.table = table;
    this.root = new THREE.Group();
    scene.add(this.root);
    this.maps = {};
    this.emitters = [];
    this.collect(name, 0, [0, 0, 0], 0);
    this.restart();
  }
  collect(name, time, at, depth) {
    const e = this.table.effects.find(x => x.name === name);
    if (!e || depth > 8) return;
    for (const m of e.emitters) this.emitters.push({ m, time: time + m.time, at: at.map((v, i) => v + (m.position[i] ?? 0)) });
    for (const l of e.links) this.collect(l.effect, time + l.time, at.map((v, i) => v + (l.position[i] ?? 0)), depth + 1);
  }
  restart() {
    this.root.clear();
    this.t = 0;
    this.live = [];
    for (const e of this.emitters) {
      const { generation: g, timeLimit: d, geneLimit: cap } = e.m;
      e.left = g >= 65535 || !d ? Math.max(1, cap) : Math.max(1, Math.round(g * d / 60));
      if (cap) e.left = Math.min(e.left, cap);
      e.gap = d / e.left;
      e.next = e.time;
    }
  }
  spawn({ m, at }) {
    const map = this.map(m);
    if (!map) return;
    const r = () => Math.random() * 2 - 1;
    const [lo = 0, hi = lo, ...axis] = m.vecRand;
    const dir = new THREE.Vector3(...[0, 1, 2].map(i => r() * (axis[i] ?? 1)));
    if (dir.lengthSq()) dir.normalize();
    const vel = dir.multiplyScalar(lo + Math.random() * (hi - lo)).add(new THREE.Vector3(...[0, 1, 2].map(i => m.vector[i] ?? 0)));
    const [s0 = 0, s1 = s0, ...sa] = m.posRand;
    const spread = s0 + Math.random() * (s1 - s0);
    const o = new THREE.Sprite(new THREE.SpriteMaterial({ map, transparent: true, depthWrite: false, blending: m.flags.includes('Light') ? THREE.AdditiveBlending : THREE.NormalBlending }));
    o.position.set(...at.map((v, i) => v + r() * spread * (sa[i] ?? 0)));
    if (m.flags.includes('RandAngle')) o.material.rotation = Math.random() * Math.PI * 2;
    this.root.add(o);
    this.live.push({ o, m, vel, age: 0, life: Math.max(1, m.life[0] + Math.random() * ((m.life[1] ?? m.life[0]) - m.life[0])) / 60 });
  }
  map(m) {
    const t = this.table.textures[m.texture];
    if (!t) return;
    const base = this.maps[m.texture] ??= new THREE.TextureLoader().load(url(t.file));
    base.colorSpace = THREE.SRGBColorSpace;
    if (!m.flags.includes('Anima4')) return base;
    const [nx, ny] = [1, 4]; // four animation frames stacked in one picture
    const f = Math.floor(Math.random() * 4);
    const c = this.maps[`${m.texture}#${f}`] ??= base.clone();
    c.repeat.set(1 / nx, 1 / ny);
    c.offset.set(f % nx / nx, Math.floor(f / nx) / ny);
    if (base.image) c.needsUpdate = true;
    return c;
  }
  step(dt) {
    this.root.scale.setScalar(0.01);
    this.t += dt;
    for (const e of this.emitters) while (e.left > 0 && this.t * 60 >= e.next) { this.spawn(e); e.left--; e.next += e.gap; }
    for (const p of this.live) {
      p.age += dt;
      const u = Math.min(1, p.age / p.life), m = p.m;
      const c = m.color.length < 6 ? [...m.color.slice(0, 3), ...m.color.slice(0, 3)] : m.color;
      const mix = i => Math.min(1, Math.max(0, (c[i] + (c[i + 3] - c[i]) * u) / 255));
      p.o.material.color.setRGB(mix(0), mix(1), mix(2), THREE.SRGBColorSpace);
      const size = m.size[0] + ((m.size[1] ?? m.size[0]) - m.size[0]) * u;
      [0, 1, 2].forEach(i => { p.vel.setComponent(i, p.vel.getComponent(i) + (m.wind[i] ?? 0) * dt); });
      p.o.position.addScaledVector(p.vel, dt);
      if (m.kind === 'line') {
        p.o.material.rotation = Math.atan2(p.vel.y, p.vel.x);
        p.o.scale.set(Math.max(size, size * (m.length[0] || 1)), size, 1);
      } else p.o.scale.set(size, size, 1);
      p.o.visible = u < 1;
      if (u >= 1) { this.root.remove(p.o); p.o.material.dispose(); }
    }
    this.live = this.live.filter(p => p.age < p.life);
    if (!this.live.length && this.emitters.every(e => e.left <= 0)) { this.idle = (this.idle ?? 0) + dt; if (this.idle > 0.5) { this.idle = 0; this.restart(); } }
  }
  dispose() {
    scene.remove(this.root);
    Object.values(this.maps).forEach(m => m.dispose());
  }
}

function showEffect(item) {
  clear3d();
  grid.visible = true;
  scene.background = new THREE.Color(0x1b1917); // additive sprites need something opaque behind them
  speed = 0.5;
  sim = new Effect(item.name, cache.vfx);
  const mid = sim.emitters.reduce((s, e) => s + e.at[1], 0) / (sim.emitters.length || 1) / 100;
  look(new THREE.Vector3(0, mid, 0), 3);
  const pace = el('small', { textContent: '0.5×' });
  const used = [...new Set(sim.emitters.map(e => e.m.texture))].filter(n => cache.vfx.textures[n]);
  $('#panel').replaceChildren(
    el('h2', { textContent: item.name }), item.note || '',
    el('p', { textContent: 'Approximate preview. The table values below are exact.' }),
    el('label', { className: 'row' }, 'Speed', el('input', { type: 'range', min: 0.1, max: 1, step: 0.1, value: 0.5, oninput: e => { speed = +e.target.value; pace.textContent = `${speed}×`; } }), pace),
    el('h3', { textContent: 'Textures' }),
    el('div', { className: 'row' }, ...used.map(n => el('img', { src: url(cache.vfx.textures[n].file), alt: n, title: n, width: 72, style: 'background:#000' }))),
    el('h3', { textContent: 'Definition' }),
    el('pre', { textContent: JSON.stringify({ links: item.links, emitters: item.emitters }, null, 1).replace(/\[\s+([^[\]{}]*?)\s+\]/g, (_, v) => `[${v.replace(/\s+/g, ' ')}]`) }));
}

// ---------- media ----------
let blob;
async function showMedia(item) {
  const video = tab === 'video';
  const player = el(video ? 'video' : 'audio', { controls: true });
  $('#media').replaceChildren(el('h2', { textContent: item.name }), player, el('p', {}, el('a', { href: url(item.file), download: '', textContent: 'Download file' })));
  player.onerror = () => say(`This browser cannot play ${item.file}.`);
  if (tab === 'music') player.onended = () => { const v = visible(); const n = v[v.indexOf(item) + 1]; if (n) select(n); };
  // loaded whole, because simple servers such as python's cannot seek inside a file
  say(`Loading ${item.name}…`);
  const data = await fetch(url(item.file)).then(r => { if (!r.ok) throw Error(`HTTP ${r.status}`); return r.blob(); });
  if (current !== item) return;
  if (blob) URL.revokeObjectURL(blob);
  player.src = blob = URL.createObjectURL(data);
  say('');
  if (!video) player.play().catch(() => {});
}

function showImage(item) {
  const z = $('#zoom');
  z.querySelector('img').src = url(item.file);
  z.querySelector('img').alt = item.name;
  z.querySelector('p').replaceChildren(`${item.name}, ${item.w}×${item.h} `, el('a', { href: url(item.file), download: '', textContent: 'Download PNG' }));
  z.showModal();
}

// ---------- browser ----------
function visible() {
  const q = $('#search').value.toLowerCase(), g = $('#group').value;
  return items.filter(i => (!g || i.group === g) && `${i.id ?? ''} ${i.name} ${i.title ?? ''} ${i.note ?? ''}`.toLowerCase().includes(q));
}

function render() {
  const v = visible();
  $('#count').textContent = `${v.length} of ${items.length}`;
  const pictures = tab === 'images';
  $('#list').hidden = pictures;
  if (pictures) {
    $('#grid').replaceChildren(...v.map(i => el('button', { onclick: () => showImage(i) }, el('img', { loading: 'lazy', src: url(i.file), alt: '' }), el('span', { textContent: i.name }), el('small', { textContent: `${i.w}×${i.h}` }))));
    return;
  }
  $('#list').replaceChildren(...v.map(i => {
    const b = el('button', { onclick: () => select(i) },
      i.thumb ? el('img', { src: url(i.thumb), alt: '', loading: 'lazy' }) : null,
      el('span', { textContent: tab === 'arenas' ? i.name : [i.id, i.title || i.name].filter(v => v != null).join('  ') }),
      el('small', { textContent: i.secs ? (i.secs < 60 ? `${i.secs.toFixed(1)} s` : clock(i.secs)) : i.clips ? `${i.clips} clips` : '' }));
    if (i === current) b.setAttribute('aria-current', 'true');
    i.button = b;
    return el('li', {}, b);
  }));
}

function select(item) {
  current?.button?.removeAttribute('aria-current');
  current = item;
  item.button?.setAttribute('aria-current', 'true');
  item.button?.scrollIntoView({ block: 'nearest' });
  say('');
  if (tab === 'vfx') return showEffect(item);
  (tab === 'models' || tab === 'arenas' ? showModel : showMedia)(item).catch(e => say(`Could not open ${item.file}: ${e.message}`));
}

async function open(name) {
  tab = name;
  history.replaceState(null, '', `#${name}`);
  document.querySelectorAll('nav button').forEach(b => b.setAttribute('aria-selected', b.dataset.tab === name));
  clear3d();
  current = undefined;
  items = [];
  $('#search').value = '';
  const solid = ['models', 'arenas', 'vfx'].includes(name);
  $('#view3d').hidden = !solid;
  $('#panel').hidden = !solid;
  $('#panel').replaceChildren();
  $('#grid').hidden = name !== 'images';
  $('#media').hidden = !['music', 'sfx', 'video'].includes(name);
  $('#media').replaceChildren();
  $('#list').replaceChildren();
  say('Loading…');
  try {
    const data = await manifest(name);
    const shots = name === 'arenas' ? new Map((await manifest('images')).map(i => [i.name.toLowerCase(), i.file])) : null;
    if (tab !== name) return;
    items = name === 'vfx' ? data.effects : data;
    if (shots) for (const i of items) i.thumb = shots.get(`ss_${i.id}`);
    say('');
  } catch (e) {
    return say(e.message);
  }
  const groups = [...new Set(items.map(i => i.group).filter(Boolean))];
  $('#group').hidden = groups.length < 2;
  $('#group').replaceChildren(new Option('All groups', ''), ...groups.map(g => new Option(g)));
  render();
  if (items.length && !['images', 'sfx', 'music'].includes(name)) select(items.find(i => i.name === 'HIT_L') ?? items[0]);
}

$('#search').oninput = render;
$('#group').onchange = render;
$('nav').append(...TABS.map(([id, label]) => {
  const b = el('button', { textContent: label, onclick: () => open(id) });
  b.role = 'tab';
  b.dataset.tab = id;
  return b;
}));
open(TABS.some(t => t[0] === location.hash.slice(1)) ? location.hash.slice(1) : 'models');
