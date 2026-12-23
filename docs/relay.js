// What the phone sends the TV: sealed with AES-GCM under the key from the
// TV's QR code, then posted to the TV's random topic on Encore's relay
// (relay/). The relay only ever sees noise. See src/pair.rs for the TV's
// side.
"use strict";

const RELAY = "https://encore-relay.gsaab.dev/";
// How long the TV has to take a message: when idle it looks every 10 s.
const TV_TAKES_MS = 30e3;
const PAIRING = "encore-pairing";

function b64decode(s) {
  const b = atob(s.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(s.length / 4) * 4, "="));
  return Uint8Array.from(b, c => c.charCodeAt(0));
}

function b64encode(bytes) {
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

// Resolves once the TV has the message, not merely the relay.
async function sendToTv(pairing, message) {
  const key = await crypto.subtle.importKey("raw", b64decode(pairing.k), "AES-GCM", false, ["encrypt"]);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const sealed = new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, new TextEncoder().encode(JSON.stringify(message))));
  const body = new Uint8Array(12 + sealed.length);
  body.set(iv);
  body.set(sealed, 12);
  const topic = RELAY + encodeURIComponent(pairing.t);
  const { id } = await relay(topic, { method: "POST", body: b64encode(body) });
  const until = Date.now() + TV_TAKES_MS;
  while (Date.now() < until) {
    await new Promise(r => setTimeout(r, 1000));
    // A lost answer isn't a lost message: ask again.
    const { waiting } = await relay(`${topic}/${id}`).catch(() => ({ waiting: true }));
    if (!waiting) return;
  }
  throw new Error("The TV didn't answer. Check that Encore is up to date and showing its QR code.");
}

async function relay(url, options) {
  let r;
  try {
    r = await fetch(url, options);
  } catch {
    throw new Error("The relay can't be reached. Check your connection, or whether something blocks it.");
  }
  if (!r.ok) throw new Error(`The relay answered ${r.status}.`);
  return r.json();
}

// The pairing outlives the trip to Spotify's sign-in page. False when the
// browser keeps nothing (its site data is blocked).
function savePairing(p) {
  try {
    localStorage.setItem(PAIRING, JSON.stringify({ ...p, at: Date.now() }));
    return true;
  } catch {
    return false;
  }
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
  try { localStorage.removeItem(PAIRING); } catch {}
}
