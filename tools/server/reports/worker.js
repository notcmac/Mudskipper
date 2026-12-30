// The team's report server: a Cloudflare Worker that takes a problem report from the launcher
// (`apps/mudskipper/src/launcher/reportsend.rs`), checks it and puts it into the team's Discord channel.
//
// The launcher is public, so everything it checks can be changed on somebody's PC. All of it is checked again here, and the
// Discord link is known here alone:
//   WEBHOOK  secret   the link of the Discord webhook
//   SALT     secret   any long random text: senders are kept as a code made with it, never by their address
//   DB       D1       an empty database; the table is made by the first report
//   BLOCKED  text     (may be left out) codes of senders who may not send any more, with spaces between
// How to set it up: README.md beside this file.

const MOST = 10_000_000;            // bytes of the zip (Discord takes 10 MB)
const MOST_UNPACKED = 300_000_000;  // bytes of the zip's files, unpacked
const MOST_MESSAGE = 1990;          // signs of the message (Discord takes 2,000)
const APART = 10 * 60;              // seconds between two reports of one sender
const DAY = 24 * 60 * 60;
const A_DAY = 3;                    // reports of one sender in a day
const ALL_A_DAY = 150;              // reports of everybody in a day
const REMOVED = "[link removed]";
const SIDES = ["# \u{1f7e2} NVIDIA\n", "# \u{1f534} AMD\n", "# \u{1f535} Intel\n", "# \u26aa Unknown card\n"];
const KINDS = ["txt", "log", "ini", "json", "jsonl", "csv", "toml"];

// ---- What may stand in a message (the same rules as the launcher's `clean` and `rude`) ----------------------------------

// Signs that show nothing or turn the text around: with them a link or a word hides from a look at it.
const UNSEEN = /[\u00ad\u200b-\u200f\u202a-\u202e\u2060-\u206f\ufeff\u{e0000}-\u{e007f}]/gu;
const CONTROL = /\p{Cc}/gu;
// The ends of names on the web that are likely in a chat; `cmac.exe` or `settings.ini` is none.
const WEB = new Set(("com net org io gg ru cn xyz co me tv info biz top site online shop app dev link club live pro uk de fr es pl br tr tw to ly cc "
  + "su ws tk ml ga cf gift store vip onion").split(" "));

export function isLink(word) {
  word = word.replace(UNSEEN, "").toLowerCase();
  if (word.includes("://") || word.includes("www.") || word.includes("discord.gg") || word.includes("](")) return true;
  return word.split(/[^\p{Alphabetic}\p{N}._-]/u).some((name) => {
    const parts = name.replace(/^\.+|\.+$/g, "").split(".");
    const end = parts.pop();
    const before = parts.pop();
    return WEB.has(end) && before !== undefined && before.length > 1 && /[a-z]/.test(before);
  });
}

export function clean(text) {
  const lines = text.split(/\r?\n/);
  const words = (line) => line.split(/[ \t]/).map((w) => (isLink(w) ? REMOVED : w.replace(UNSEEN, "").replace(CONTROL, "")));
  return lines.map((line) => words(line).join(" ")).join("\n").trim();
}

// A sign as the plain letter it stands for: accents off, and the usual tricks (`4` for a, `$` for s, letters of another
// alphabet that look the same).
const PLAIN = new Map();
for (const [to, from] of Object.entries({
  a: "4@àáâãäåąа", b: "8", c: "çćčс", e: "3€èéêëęěеё", g: "ğ9", i: "1!|ìíîïıі", l: "ł", n: "ñń", o: "0òóôõöøőо", p: "р", s: "5$śşš", t: "7",
  u: "ùúûüű", x: "х", y: "ýÿу", z: "źżž",
})) for (const c of from) PLAIN.set(c, to);

// The words nobody may send, as marks of them (FNV-1a, 64 bits): this file is public too. In front of each how it counts: `w` the
// whole word, `s` a word that begins so, `a` anywhere in one. The same list as `apps/mudskipper/assets/blocked-words.txt`.
// blocked-words-begin
const WORDS = `a 009a444e69532bc2
a 0be4c4d37df71406
a 32d4c8e880b09920
a 45560c6e1d5eecb7
a 7024e3c4073b149f
a 9aae507537d64ca2
s 1359df58e47f8fda
s 20ae424676455c0f
s 20cca35d6b183a7f
s 20dc3ebadd01b484
s 2399eef3ba943875
s 356ac7a9c4fd7b74
s 3ad03ed63fc95d1a
s 3b99f1104f0e5420
s 4587acbdc7c4ba37
s 470e209c3e6f238f
s 591e77560ab0cb09
s 5f2dd21e907c16da
s 600024f2d4f9dd79
s 67ea3cbd93f2f225
s 883442217fbc98d0
s 8a4d4c0a67b4c506
s 9701663715ee0a67
s 9abe5f38c3da93ea
s a4df18dd2fe056f9
s b09a27006d833ddd
s b3a9afeaffe7c9ca
s b55041a57b934884
s bb49e78def80ed04
s e08affe0d4920ed4
s f33a4a78088ca5ff
w 03632e0deb843dce
w 0bc610911959ab62
w 1403a8c177212846
w 2399dff3ba941ef8
w 276df0c20d4418b9
w 3565c6ced4072262
w 39052d1f42568ffd
w 3de41337cae5a27a
w 3f500057bf5047fb
w 4337018ab21a6df2
w 45c4fea731b4e827
w 4e1957a2dbbd82a7
w 4f88a5414b3add1d
w 503b2c40c7953c51
w 50e539aca2e83e61
w 571a41ae13a64c2e
w 5937aac806370066
w 5b39378e135dade3
w 5f60bd1e90a74cc4
w 600e3bf2d50641ea
w 600e42f2d5064dcf
w 60371af2d5290eeb
w 622a45762504d12e
w 62fac28da9d5a4ee
w 6c95f037e64da47c
w 7010ff4ead8c0e80
w 8b45548adbb248fb
w 8b99ab19095527ea
w 8e949f60aa6011c1
w 9ce4d5720e9c8f65
w a6fa30519692f94e
w adb84b46f3cfc87a
w ade84046f3f8d98b
w afcaca3891836ffc
w afddcdb1c7eee185
w b7d41ddead89c9d6
w b7d425dead89d76e
w b8ae11efcc475af5
w b9300e831bac8f71
w b9e23d7612f1f318
w c08201a5366954b2
w c3521a6503d08905
w c4c67b16bae9f502
w c5cf1b84b68ffae6
w d0f08d4e4f41761d
w d1b41ac565d5ef03
w d21ad2824abfbe1e
w d2a564c0e72fc107
w dcb97d18fee001bd
w dff4760dd7396af1
w e5381d1a15698c18
w e9f1dd580421fe5c
w ef315f7916a3110a
w ef8b99d72158c429
w f2efa5a783f34be8
w f48adc936f842787
w f5eb6b2ddaf8dd3a
w f8f0c5b0e4fd66e9
w fff51a2b1fc06cba`;
// blocked-words-end

const listOf = (text) => {
  const list = new Map();
  for (const line of text.split("\n")) {
    const [how, mark] = line.trim().split(" ");
    if (!mark) continue;
    const high = parseInt(mark.slice(0, 8), 16), low = parseInt(mark.slice(8), 16);
    list.set(low, [...(list.get(low) ?? []), [high, how]]);
  }
  return list;
};
const LIST = listOf(WORDS);
const UTF8 = new TextEncoder();

function hit(word, list) {
  const LONGEST = 16;
  const bytes = word.map((c) => UTF8.encode(c));
  for (let from = 0; from < word.length; from++) {
    let high = 0xcbf29ce4, low = 0x84222325;
    for (let to = from; to < word.length && to < from + LONGEST; to++) {
      for (const byte of bytes[to]) {
        // (Times 2^40 + 0x1b3, in two halves of 32 bits.)
        low = (low ^ byte) >>> 0;
        const product = low * 0x1b3;
        high = (high * 0x1b3 + Math.floor(product / 2 ** 32) + ((low << 8) >>> 0)) % 2 ** 32;
        low = product % 2 ** 32;
      }
      if (to === from) continue;
      for (const [other, how] of list.get(low) ?? []) {
        if (other === high && (how === "a" || (from === 0 && (how === "s" || to === word.length - 1)))) return true;
      }
    }
  }
  return false;
}

// `word` with every sign that comes more than twice in a row there `keep` times.
function shorter(word, keep) {
  const out = [];
  for (let i = 0; i < word.length; ) {
    let end = i;
    while (end < word.length && word[end] === word[i]) end++;
    for (let n = Math.min(end - i, end - i > 2 ? keep : 2); n > 0; n--) out.push(word[i]);
    i = end;
  }
  return out;
}

export function rude(text, list = LIST) {
  const lower = text.replace(UNSEEN, "").toLowerCase();
  const all = lower.split(/[^\p{Alphabetic}\p{N}@$!|€]/u).filter(Boolean).map((w) => [...w]);
  // Letters one by one ("a b c"): as one word too.
  let run = [];
  for (const word of [...all, null]) {
    if (word?.length === 1) { run.push(word[0]); continue; }
    if (run.length > 2) all.push(run);
    run = [];
  }
  const sign = (c) => "@$!|€".includes(c);
  return all.some((word) => {
    let from = 0, to = word.length;
    while (from < to && sign(word[from])) from++;
    while (to > from && sign(word[to - 1])) to--;
    const bare = from < to ? word.slice(from, to) : word;
    return [word, bare].some((w) => [w, w.map((c) => PLAIN.get(c) ?? c)].some((v) => hit(shorter(v, 2), list) || hit(shorter(v, 1), list)));
  });
}

// ---- What may stand in the file ---------------------------------------------------------------------------------------------

// Whether `bytes` are a zip of plain text files alone, as the launcher packs them: read from its list at the end, and the end is the end.
// Each file's own header has to say what the list says, one file right behind the other: some programs read the one, some the other.
export function plainZip(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const end = bytes.length - 22;
  if (end < 0 || view.getUint32(end, true) !== 0x06054b50 || view.getUint16(end + 20, true) !== 0) return false;
  const count = view.getUint16(end + 10, true), from = view.getUint32(end + 16, true);
  if (count > 200 || from + view.getUint32(end + 12, true) !== end) return false;
  let at = from, file = 0, unpacked = 0;
  for (let n = 0; n < count; n++) {
    if (at + 46 > end || view.getUint32(at, true) !== 0x02014b50) return false;
    const [name, extra, comment] = [28, 30, 32].map((o) => view.getUint16(at + o, true));
    if (at + 46 + name > end) return false;
    const text = new TextDecoder().decode(bytes.subarray(at + 46, at + 46 + name));
    const kind = text.split(".").pop().toLowerCase();
    if (!/^[\w./ ()+-]+$/.test(text) || text.includes("..") || text.startsWith("/") || !KINDS.includes(kind)) return false;
    // (What stands in the list: flags, how it is packed, checksum, both sizes and where the file is; in its own header 2 bytes earlier.)
    const [flags, method] = [8, 10].map((o) => view.getUint16(at + o, true));
    const [packed, size, offset] = [20, 24, 42].map((o) => view.getUint32(at + o, true));
    if ((flags & ~0x0800) !== 0 || (method !== 8 && (method !== 0 || packed !== size))) return false;
    if (offset !== file || file + 30 + name > from || view.getUint32(file, true) !== 0x04034b50) return false;
    for (let o = 8; o < 30; o++) if (bytes[at + o] !== bytes[file + o - 2]) return false;
    for (let o = 0; o < name; o++) if (bytes[at + 46 + o] !== bytes[file + 30 + o]) return false;
    file += 30 + name + view.getUint16(file + 28, true) + packed;
    unpacked += size;
    if (unpacked > MOST_UNPACKED) return false;
    at += 46 + name + extra + comment;
  }
  return at === end && file === from;
}

// ---- Who sent how much ------------------------------------------------------------------------------------------------------

async function code(text, salt) {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", UTF8.encode(`${salt}\n${text}`)));
  return [...digest.slice(0, 6)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

// An address as far as it stands for one sender: of an IPv6 address the first 64 bits, for the rest changes by itself and as its owner likes.
export function net(address) {
  if (!address.includes(":")) return address;
  const v4 = address.match(/^::ffff:(\d+\.\d+\.\d+\.\d+)$/i);
  if (v4) return v4[1];
  const [front, back] = address.toLowerCase().split("::");
  const groups = (part) => (part ? part.split(":") : []);
  const [first, last] = [groups(front), groups(back)];
  const all = back === undefined ? first : [...first, ...Array(Math.max(0, 8 - first.length - last.length)).fill("0"), ...last];
  return all.slice(0, 4).map((g) => g.replace(/^0+(?=.)/, "")).join(":");
}

// Notes the report if it may go now: its row, or null. One statement, so two at the same time cannot both pass.
async function taken(db, sender, words, now) {
  await db.prepare("CREATE TABLE IF NOT EXISTS sent (id INTEGER PRIMARY KEY, sender TEXT NOT NULL, words TEXT NOT NULL, at INTEGER NOT NULL)").run();
  await db.prepare("DELETE FROM sent WHERE at < ?1").bind(now - DAY).run();
  const row = await db.prepare(
    "INSERT INTO sent (sender, words, at) SELECT ?1, ?2, ?3 "
    + "WHERE NOT EXISTS (SELECT 1 FROM sent WHERE sender = ?1 AND at > ?3 - ?4) "
    + "AND (SELECT COUNT(*) FROM sent WHERE sender = ?1) < ?5 AND (SELECT COUNT(*) FROM sent) < ?6 "
    + "AND NOT EXISTS (SELECT 1 FROM sent WHERE words = ?2 AND words <> '') RETURNING id",
  ).bind(sender, words, now, APART, A_DAY, ALL_A_DAY).first();
  return row?.id ?? null;
}

// ---- The report -------------------------------------------------------------------------------------------------------------

const say = (status, text) => new Response(text, { status, headers: { "content-type": "text/plain; charset=utf-8" } });

// The message and the title as they may stand in the channel, or why not. `sender`: the code to block somebody by.
export function checked(payload, sender, list = LIST) {
  const { content, thread_name: title } = payload ?? {};
  if (typeof content !== "string" || content.length > 2 * MOST_MESSAGE || (title !== undefined && typeof title !== "string")) return { bad: "not a report" };
  if (!SIDES.some((side) => content.startsWith(side)) || !content.includes("\n**What happened:**\n")) return { bad: "not a report" };
  if (rude(content, list) || rude(title ?? "", list)) return { bad: "a word in it may not be sent" };
  const foot = `\n-# sender ${sender}`;
  const text = [...clean(content)].slice(0, MOST_MESSAGE - foot.length).join("") + foot;
  return {
    said: clean(content.slice(content.indexOf("\n**What happened:**\n") + 20)).replace(/^(> )?\(nothing written\)$/, "").toLowerCase(),
    message: { content: text, allowed_mentions: { parse: [] }, flags: 4 },
    title: [...clean((title ?? "Report").replace(/\s+/g, " "))].slice(0, 100).join("") || "Report",
  };
}

async function post(webhook, message, name, bytes) {
  const form = new FormData();
  form.append("payload_json", JSON.stringify(message));
  form.append("files[0]", new Blob([bytes], { type: "application/zip" }), name);
  const url = new URL(webhook);
  url.searchParams.set("wait", "true");
  return fetch(url, { method: "POST", body: form, redirect: "error" });
}

export default {
  async fetch(request, env) {
    if (new URL(request.url).pathname !== "/new") return say(404, "nothing here");
    if (request.method !== "POST") return say(405, "reports only");
    if (!env.WEBHOOK || !env.SALT || !env.DB) return say(503, "the report server is not set up");
    const size = Number(request.headers.get("content-length"));
    if (!(size > 0) || size > MOST + 20_000) return say(413, "too large");
    let payload, file;
    try {
      const form = await request.formData();
      payload = JSON.parse(form.get("payload_json"));
      file = form.get("files[0]");
    } catch {
      return say(400, "not a report");
    }
    if (typeof file !== "object" || file === null || file.size > MOST) return say(400, "not a report");
    const sender = await code(net(request.headers.get("cf-connecting-ip") ?? ""), env.SALT);
    if ((env.BLOCKED ?? "").split(/\s+/).includes(sender)) return say(403, "this sender may not send reports");
    const report = checked(payload, sender);
    if (report.bad) return say(400, report.bad);
    const bytes = new Uint8Array(await file.arrayBuffer());
    if (!plainZip(bytes)) return say(400, "the file is not a report");
    const row = await taken(env.DB, sender, report.said ? await code(report.said, "") : "", Math.floor(Date.now() / 1000));
    if (row === null) return say(429, "too many reports");
    const name = `${(file.name || "report").replace(/\.zip$/i, "").replace(/[^\w.-]/g, "").slice(0, 80) || "report"}.zip`;
    // (A forum takes a message with a title alone, any other channel one without: code 220003.)
    let answer = await post(env.WEBHOOK, { ...report.message, thread_name: report.title }, name, bytes);
    if (answer.status === 400 && (await answer.text()).includes("220003")) answer = await post(env.WEBHOOK, report.message, name, bytes);
    if (answer.ok) return say(200, "sent");
    // (It did not go: the sender may try again. What Discord said stays here, for it can name the link.)
    await env.DB.prepare("DELETE FROM sent WHERE id = ?1").bind(row).run();
    console.log("Discord did not take a report", answer.status);
    return say(answer.status === 429 ? 429 : 502, "the channel did not take it");
  },
};
