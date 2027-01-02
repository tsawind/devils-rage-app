// Patch 74: Client settings, Client tuning and Setups are one place, "Client setups", with a tab each.
(() => {
  const TABS = [
    ["profiles.html", "Client settings", "Copy one client's settings to the others, profiles, backups"],
    ["tuning.html", "Client tuning", "Sound, graphics and multibox presets, plus a setup guide"],
    ["same.html", "Same setup", "Make clients the same, part by part: windows, overview, shortcuts, neocom… See who differs, take it back, keep and share setups"],
    ["setups.html", "Setups", "Where every client opens, each account's keys, overview and effects, compare setups"],
    ["simulator.html", "Simulator", "A profile's windows, settings and shortcuts without EVE open: see them, change them, write them back; make fresh clients"],
    ["tidy.html", "Tidy", "What's in EVE's settings folder and your recordings: what's in use, old copies and backups to zip or put in the Recycle Bin"],
  ];
  const here = location.pathname.split("/").pop() || "";
  const h1 = document.querySelector("header h1");
  if (!h1) return;
  const style = document.createElement("style");
  style.textContent = `
    .setuptabs { display: flex; align-items: center; gap: 4px; }
    .setuptabs b { font-size: 18px; font-weight: 600; margin-right: 10px; }
    .setuptabs a { color: #8a8a92; text-decoration: none; padding: 4px 10px; border-radius: 6px; font-size: 14px; border: 1px solid transparent; }
    .setuptabs a:hover { color: #e6e6ea; border-color: #2c2c33; }
    .setuptabs a.on { color: #fff; border-color: #d6242c; background: #1c1013; }`;
  document.head.append(style);
  const nav = document.createElement("nav");
  nav.className = "setuptabs";
  const title = document.createElement("b");
  title.textContent = "Client setups";
  nav.append(title);
  // 22 Nov: Setups lives in Devil's Peepshow (its own program); Client settings and tuning stay
  // in the Devils app. In Peepshow, Setups stands alone; in the app, its tab opens Peepshow.
  // 8 Dec: Tidy works in both programs, so Peepshow shows Setups and Tidy as tabs.
  if (window.__PEEPSHOW__) {
    for (const [page, name, what] of TABS.filter(t => t[0] === "same.html" || t[0] === "setups.html" || t[0] === "simulator.html" || t[0] === "tidy.html")) {
      const a = document.createElement("a");
      a.href = page; a.textContent = name; a.title = what;
      if (page === here) a.className = "on";
      nav.append(a);
    }
    h1.replaceWith(nav);
    return;
  }
  const invoke = (cmd, args) => window.__TAURI_INTERNALS__.invoke(cmd, args);
  let peepshow = false;
  invoke("peepshow_status").then(st => { peepshow = !!(st && st.installed); }).catch(() => {});
  for (const [page, name, what] of TABS) {
    const a = document.createElement("a");
    a.href = page; a.textContent = name; a.title = what;
    if (page === here) a.className = "on";
    if (page === "setups.html") {
      a.title = what + " (in Devil's Peepshow)";
      a.addEventListener("click", (e) => {
        if (!peepshow) return;
        e.preventDefault();
        invoke("open_peepshow", { page: "setups.html" }).catch(() => {});
      });
    }
    nav.append(a);
  }
  h1.replaceWith(nav);
})();
