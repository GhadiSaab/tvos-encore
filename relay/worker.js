// The pairing relay: holds what the phone sends until the TV takes it. The
// messages are sealed with a key only the TV's QR code holds (src/pair.rs,
// docs/relay.js), so this sees noise, and keeps it ten minutes at most.
//
//   POST   /<topic>       the phone sends a message        201 {"id"}
//   GET    /<topic>       the TV asks what's waiting       200 {"messages":[{"id","message"}]}
//   DELETE /<topic>/<id>  the TV has it: it's deleted      204
//   GET    /<topic>/<id>  the phone asks if the TV has it  200 {"waiting"}

import { DurableObject } from "cloudflare:workers";

const PAGE_ORIGIN = "https://ghadisaab.github.io";
const KEEP_MS = 10 * 60 * 1000;
const MAX_BYTES = 4096;
const MAX_WAITING = 8;

const PATH = /^\/(encore-[0-9a-f]{32})(?:\/([0-9a-f-]{36}))?$/;
const HEADERS = {
  "Access-Control-Allow-Origin": PAGE_ORIGIN,
  "Access-Control-Allow-Methods": "GET, POST",
  "Access-Control-Max-Age": "86400",
  "Cache-Control": "no-store",
};

const json = (status, body) => Response.json(body, { status, headers: HEADERS });
const empty = status => new Response(null, { status, headers: HEADERS });

export default {
  async fetch(request, env) {
    if (request.method === "OPTIONS") return empty(204);
    const [, topic, id] = PATH.exec(new URL(request.url).pathname) || [];
    if (!topic) return json(404, { error: "not found" });
    try {
      return await answer(request, env, topic, id);
    } catch (err) {
      // Answered here, so that the page can read it: Cloudflare's own error
      // page has no CORS headers.
      console.error(err);
      return json(503, { error: "try again" });
    }
  },
};

async function answer(request, env, topic, id) {
  // Storage fails now and then: twice more, each on a new stub. Every
  // call can safely be made again.
  const store = async call => {
    for (let tries = 1; ; tries++) {
      try {
        return await call(env.TOPICS.get(env.TOPICS.idFromName(topic)));
      } catch (err) {
        if (tries === 3) throw err;
        await new Promise(r => setTimeout(r, 100 * tries));
      }
    }
  };

  switch (`${request.method} ${id ? "message" : "topic"}`) {
    case "POST topic": {
      const { success } = await env.SENDS.limit({ key: request.headers.get("CF-Connecting-IP") || "unknown" });
      if (!success) return json(429, { error: "too many messages" });
      const message = await readUpTo(request, MAX_BYTES);
      if (message === null) return json(413, { error: "too long" });
      if (!/^[A-Za-z0-9_-]+$/.test(message)) return json(400, { error: "not a sealed message" });
      const sent = crypto.randomUUID();
      return (await store(t => t.send(sent, message))) ? json(201, { id: sent }) : json(429, { error: "too many waiting" });
    }
    case "GET topic":
      return json(200, { messages: await store(t => t.waiting()) });
    case "GET message":
      return json(200, { waiting: await store(t => t.isWaiting(id)) });
    case "DELETE message":
      await store(t => t.take(id));
      return empty(204);
    default:
      return json(405, { error: "method not allowed" });
  }
}

// The body as text, or null past `max` bytes, without reading the rest.
async function readUpTo(request, max) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request.body ?? []) {
    size += chunk.byteLength;
    if (size > max) return null;
    chunks.push(chunk);
  }
  return new Blob(chunks).text();
}

// One pairing's waiting messages. The methods are called over RPC.
export class Topic extends DurableObject {
  async #live() {
    const all = await this.ctx.storage.list();
    return [...all].filter(([, m]) => m.at + KEEP_MS > Date.now()).sort(([, a], [, b]) => a.at - b.at);
  }

  async send(id, message) {
    if ((await this.#live()).filter(([k]) => k !== id).length >= MAX_WAITING) return false;
    await this.ctx.storage.put(id, { message, at: Date.now() });
    await this.ctx.storage.setAlarm(Date.now() + KEEP_MS);
    return true;
  }

  async waiting() {
    return (await this.#live()).map(([id, { message }]) => ({ id, message }));
  }

  async isWaiting(id) {
    return (await this.#live()).some(([k]) => k === id);
  }

  async take(id) {
    await this.ctx.storage.delete(id);
  }

  // Ten minutes after the last message, nothing is left.
  async alarm() {
    await this.ctx.storage.deleteAll();
  }
}
