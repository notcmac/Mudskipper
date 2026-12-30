// The tests of worker.js, run by test.ps1 (in a browser without a window: nothing has to be installed). They follow the launcher's
// (`reportsend.rs`), so that both sides hold the same rules. `sent` stands for what the channel was given.

async function tests(note = () => {}) {
  const failed = [];
  let count = 0;
  const is = (what, got, want) => {
    count++;
    note(what);
    if (JSON.stringify(got) !== JSON.stringify(want)) failed.push(`${what}: ${JSON.stringify(got)} and not ${JSON.stringify(want)}`);
  };

  for (const link of ["https://evil.example/x", "HTTP://EVIL.EXAMPLE", "hxxps://evil.example", "www.evil.example", "discord.gg/abc", "evil.com", "(evil.ru/x)",
    "[free](evil)", "e\u200bvil.com"]) is(link, clean(`look ${link} here`), `look ${REMOVED} here`);
  for (const fine of ["cmac.exe stopped", "settings.ini and play.log", "60.5 fps at 2.2.5", "It stopped.Then black", "3440x1440, 1.5x", "a road/bridge"]) is(fine, clean(fine), fine);
  is("signs that show nothing", clean("one\r\ntwo\u0007\u202e"), "one\ntwo");

  // (The list says no word: a made-up one stands for them.)
  for (const bad of ["zorbleek", "you ZORBLEEK!", "z0rbl33k", "zorbleeeeek", "z o r b l e e k", "z.o.r.b.l.e.e.k", "zörbléék", "zor\u200bbleek", "$zorbleek$"]) is(bad, rude(bad), true);
  for (const fine of ["zorbleeks", "azorbleek", "The brake pedal does nothing, the screen is black and the shadows flicker.", "La pantalla se queda negra, el coche negro desaparece.",
    "Shit, it crashed again!!! Nigeria mod, Niger river, 4090, raccoon, spice, Pakistan", ""]) is(fine, rude(fine), false);
  is("the list", LIST.size > 60, true);

  const zip = (names) => {
    const parts = [], list = [];
    let at = 0;
    const put = (out, sizes) => { const b = new DataView(new ArrayBuffer(sizes.reduce((a, [s]) => a + s, 0))); let o = 0; for (const [s, v] of sizes) { s === 4 ? b.setUint32(o, v, true) : b.setUint16(o, v, true); o += s; } out.push(new Uint8Array(b.buffer)); };
    for (const name of names) {
      const n = UTF8.encode(name);
      put(parts, [[4, 0x04034b50], [2, 20], [2, 0], [2, 0], [4, 0], [4, 0], [4, 0], [4, 0], [2, n.length], [2, 0]]);
      parts.push(n);
      put(list, [[4, 0x02014b50], [2, 20], [2, 20], [2, 0], [2, 0], [4, 0], [4, 0], [4, 0], [4, 0], [2, n.length], [2, 0], [2, 0], [2, 0], [2, 0], [4, 0], [4, at]]);
      list.push(n);
      at += 30 + n.length;
    }
    const length = list.reduce((a, b) => a + b.length, 0);
    put(list, [[4, 0x06054b50], [2, 0], [2, 0], [2, names.length], [2, names.length], [4, length], [4, at], [2, 0]]);
    const all = [...parts, ...list], out = new Uint8Array(all.reduce((a, b) => a + b.length, 0));
    all.reduce((o, b) => (out.set(b, o), o + b.length), 0);
    return out;
  };
  is("the launcher's zip", plainZip(zip(["support.txt", "logs/run-2026-12-22_01-14-32-play.txt", "data/0000ABCD/crashes.log", "settings.ini"])), true);
  for (const names of [["support.txt", "run.exe"], ["a/../../b.txt"], ["/a.txt"], ["C:\\a.txt"], ["noend"], ["a.txt.scr"]]) is(names.join(), plainZip(zip(names)), false);
  // (The list of `zip(["a.txt", "b.txt"])` begins at 70, each file's own header is 35 bytes long.)
  const twisted = (...changes) => { const made = zip(["a.txt", "b.txt"]); for (const [at, value] of changes) made[at] = value; return plainZip(made); };
  is("two files", twisted(), true);
  is("a name that is another in the file's own header", twisted([30, 120]), false);
  is("a size that is another there", twisted([22, 1]), false);
  is("a locked file", twisted([6, 1], [78, 1]), false);
  is("a file that is told twice", twisted([70 + 51 + 42, 0]), false);
  is("something no list tells of", twisted([70 + 20, 1]), false);
  const large = (byte) => twisted([8, 8], [25, byte], [70 + 10, 8], [70 + 27, byte]);
  is("a file of 268 MB", large(0x10), true);
  is("one of 537 MB", large(0x20), false);

  is("an IPv4 address", net("1.2.3.4"), "1.2.3.4");
  is("one written as IPv6", net("::ffff:1.2.3.4"), "1.2.3.4");
  for (const same of ["2001:db8:0:7::1", "2001:0DB8:0000:0007:aaaa:bbbb:cccc:dddd", "2001:db8:0:7:1:2:3::"]) is(same, net(same), "2001:db8:0:7");
  is("another net", net("2001:db8:0:8::1"), "2001:db8:0:8");
  is("a short one", net("2001:db8::1"), "2001:db8:0:0");
  is("no zip", plainZip(UTF8.encode("PK\u0003\u0004 and nothing that follows it at all")), false);
  is("a zip with something behind it", plainZip(new Uint8Array([...zip(["a.txt"]), 1])), false);

  const said = (words) => `# \u{1f7e2} NVIDIA\n**Card:** NVIDIA GeForce RTX 5070 Ti, 16 GB\n**PC:** Ryzen 7 9800X3D 8-Core, 31 GB RAM\n**Mudskipper:** 2.2.5\n**What happened:**\n${words}`;
  const good = checked({ content: said("> black windows @everyone\n> see evil.com"), thread_name: "\u{1f7e2} NVIDIA | RTX 5070 Ti | black" }, "abc");
  is("the message", good.message, { content: `${said(`> black windows @everyone\n> see ${REMOVED}`)}\n-# sender abc`, allowed_mentions: { parse: [] }, flags: 4 });
  is("the title", good.title, "\u{1f7e2} NVIDIA | RTX 5070 Ti | black");
  is("nothing written", checked({ content: said("(nothing written)") }, "a").said, "");
  is("a long one", [...checked({ content: said(`> ${"x".repeat(3000)}`) }, "a").message.content].length <= MOST_MESSAGE, true);
  for (const bad of [null, {}, { content: "buy this" }, { content: said("> z0rbleek") }, { content: said("> x"), thread_name: "zorbleek" }, { content: said("x".repeat(9000)) }]) is(JSON.stringify(bad)?.slice(0, 40), "bad" in checked(bad, "a"), true);

  // The whole way, with a database and a channel made up here.
  const rows = [];
  let now = 0;
  const db = {
    prepare: (sql) => ({
      bind(...a) { this.a = a; return this; },
      async run() { if (sql.startsWith("DELETE FROM sent WHERE id")) rows.splice(rows.findIndex((r) => r.id === this.a[0]), 1); if (sql.includes("at <")) for (let i = rows.length; i--; ) if (rows[i].at < this.a[0]) rows.splice(i, 1); },
      async first() {
        const [sender, words, at, apart, aDay, all] = this.a;
        const own = rows.filter((r) => r.sender === sender);
        if (own.some((r) => r.at > at - apart) || own.length >= aDay || rows.length >= all || rows.some((r) => r.words === words && words !== "")) return null;
        rows.push({ id: rows.length + 1000 + at, sender, words, at });
        return rows.at(-1);
      },
    }),
  };
  const sent = [];
  let answers = [200];
  const [fetchBefore, nowBefore] = [globalThis.fetch, Date.now];
  globalThis.fetch = async (url, how) => { sent.push([String(url), JSON.parse(how.body.get("payload_json")), how.body.get("files[0]").name]); const s = answers.length > 1 ? answers.shift() : answers[0]; return new Response(s === 400 ? '{"code": 220003}' : "", { status: s }); };
  Date.now = () => now * 1000;
  const env = { WEBHOOK: "https://discord.invalid/api/webhooks/1/secret", SALT: "salt", DB: db };
  const send = async (words, { ip = "1.1.1.1", file = zip(["support.txt"]), more = {}, path = "/new", method = "POST" } = {}) => {
    const form = new FormData();
    form.append("payload_json", JSON.stringify({ content: said(`> ${words}`), thread_name: "t" }));
    form.append("files[0]", new Blob([file]), "bug report.zip");
    const made = new Request("https://reports.invalid/new", { method: "POST", body: form });
    const heads = new Map([["content-length", "2000"], ["cf-connecting-ip", ip]]);
    const answer = await worker.fetch({ url: `https://reports.invalid${path}`, method, headers: { get: (n) => heads.get(n) ?? null }, formData: () => made.formData() }, { ...env, ...more });
    const text = await answer.text();
    if (text.includes("secret")) failed.push("an answer says the link");
    return answer.status;
  };
  now = 1_000_000;
  is("one goes", await send("one"), 200);
  is("where to, and under which name", [sent[0][0], sent[0][1].thread_name, sent[0][2]], ["https://discord.invalid/api/webhooks/1/secret?wait=true", "t", "bugreport.zip"]);
  is("the next at once does not", await send("two"), 429);
  is("somebody else's does", await send("two", { ip: "2.2.2.2" }), 200);
  now += 601;
  is("the same words do not", await send("one"), 429);
  is("others do", await send("three"), 200);
  now += 601;
  is("a third", await send("four"), 200);
  now += 601;
  is("no fourth in a day", await send("five"), 429);
  now += 86_400;
  is("the next day", await send("five"), 200);
  is("a program in the zip", await send("six", { ip: "3", file: zip(["a.exe"]) }), 400);
  is("a slur", await send("zorbleek", { ip: "3" }), 400);
  is("none was noted for those", await send("seven", { ip: "3" }), 200);
  const who = sent.at(-1)[1].content.match(/-# sender (\w+)$/)[1];
  is("a blocked sender", await send("eight", { ip: "3", more: { BLOCKED: `x ${who}` } }), 403);
  is("one from an IPv6 address", await send("eleven", { ip: "2001:db8:0:7::1" }), 200);
  is("and the next from its neighbour", await send("twelve", { ip: "2001:db8:0:7:9::2" }), 429);
  answers = [500];
  is("the channel is down", await send("nine", { ip: "4" }), 502);
  answers = [400, 200];
  is("and it may be tried again, in a channel that is no forum", await send("nine", { ip: "4" }), 200);
  is("which gets no title", "thread_name" in sent.at(-1)[1], false);
  answers = [200];
  is("another page", await send("x", { path: "/" }), 404);
  is("a look", await send("x", { method: "GET" }), 405);
  is("not set up", await send("x", { more: { WEBHOOK: "" } }), 503);
  [globalThis.fetch, Date.now] = [fetchBefore, nowBefore];
  return `${count - failed.length} passed, ${failed.length} failed${failed.map((f) => `\n${f}`).join("")}`;
}
