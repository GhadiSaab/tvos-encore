// What the phone sends the TV: sealed with AES-GCM under the key from the
// TV's QR code, then posted to the TV's random topic on ntfy.sh. The relay
// only ever sees noise. See src/pair.rs for the TV's side.
"use strict";

const RELAY = "https://ntfy.sh/";
const PAIRING = "encore-pairing";

function b64decode(s) {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(s.length / 4) * 4, "="));
  return Uint8Array.from(b, c => c.charCodeAt(0));
}

function b64encode(bytes) {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function sendToTv(pairing, message) {
  const key = await crypto.subtle.importKey("raw", b64decode(pairing.k), "AES-GCM", false, ["encrypt"]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const sealed = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify(message))));
  const body = new Uint8Array(12 + sealed.length);
  body.set(iv);
  body.set(sealed, 12);
  const r = await fetch(RELAY + encodeURIComponent(pairing.t), { method: "POST", body: b64encode(body) });
  if (!r.ok) throw new Error(`The relay answered ${r.status}.`);
}

// The pairing outlives the trip to Spotify's sign-in page.
function savePairing(p) {
  localStorage.setItem(PAIRING, JSON.stringify({ ...p, at: Date.now() }));
}

function loadPairing() {
  try {
    const p = JSON.parse(localStorage.getItem(PAIRING) || "null");
    return p && Date.now() - p.at < 3600e3 ? p : null;
  } catch {
    return null;
  }
}

function forgetPairing() {
  localStorage.removeItem(PAIRING);
}
