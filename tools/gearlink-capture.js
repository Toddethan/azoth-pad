// Records what ASUS Gear Link says to the keyboard, so the command that turns
// on the live key-depth stream can be found.
//
// 1. Open Gear Link in Chrome or Edge, press F12, open the Console tab.
// 2. Paste this whole file and press Enter.
// 3. Open the page that shows key depth moving live and press W slowly.
// 4. Type  azothSave()  and press Enter. It downloads capture-gearlink.txt.
//
// It only listens. Nothing is sent to the keyboard or to the internet.
(() => {
  if (!navigator.hid) return console.error("This browser has no WebHID. Use Chrome or Edge.");
  const t0 = performance.now(), log = [], seen = new WeakSet();
  const hex = (d) => {
    const u = ArrayBuffer.isView(d) ? new Uint8Array(d.buffer, d.byteOffset, d.byteLength) : new Uint8Array(d);
    return [...u].map((b) => b.toString(16).padStart(2, "0")).join(" ").toUpperCase();
  };
  const id = (n) => n.toString(16).padStart(2, "0").toUpperCase();
  const add = (dir, dev, rid, data) => {
    if (log.length >= 100000) return;
    const page = (dev.collections[0]?.usagePage ?? 0).toString(16).toUpperCase();
    log.push(`${((performance.now() - t0) / 1000).toFixed(4)} ${dir} ${page} ${id(rid)} ${hex(data)}`);
  };
  const listen = (dev) => {
    if (seen.has(dev)) return;
    seen.add(dev);
    dev.addEventListener("inputreport", (e) => add("IN", dev, e.reportId, e.data));
  };
  for (const name of ["sendReport", "sendFeatureReport"]) {
    const original = HIDDevice.prototype[name];
    HIDDevice.prototype[name] = function (rid, data) {
      listen(this);
      add(name === "sendReport" ? "OUT" : "FEATURE", this, rid, data);
      return original.call(this, rid, data);
    };
  }
  navigator.hid.getDevices().then((ds) => { ds.forEach(listen); console.log(`Recording ${ds.length} HID device(s).`); });
  window.azothSave = () => {
    const a = document.createElement("a");
    a.href = URL.createObjectURL(new Blob([log.join("\n")], { type: "text/plain" }));
    a.download = "capture-gearlink.txt";
    a.click();
    return `${log.length} reports saved`;
  };
})();
