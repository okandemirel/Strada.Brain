// The local page server of the live differential. Every host is served by this one port; a log
// of what arrived is read and cleared at `/__log`. Run alone it prints its port.
import { createServer } from "node:http";
import { pathToFileURL } from "node:url";

const page = (title, body, head = "") =>
  `<!doctype html><html><head><meta charset="utf-8"><title>${title}</title>${head}</head><body>${body}</body></html>`;

const pages = {
  "site.example/": () => [200, {}, page("Home é𝔸", `<h1>Welcome</h1>
    <p>Line one<br>Line two</p>
    <input id="name"><input id="other">
    <select id="pick"><option value="a">A</option><option value="b">B</option></select>
    <button id="go" onclick="location.href='/two'">go</button>
    <button id="away" onclick="location.href='http://other.example/'">away</button>
    <button id="in" onclick="location.href='http://127.0.0.1:1/'">in</button>
    <a id="dl" href="/file" download>file</a>
    <img src="/pixel.png"><script src="/app.js"></script>
    <div style="height:3000px">tall</div>`)],
  "site.example/two": () => [200, {}, page("Two", "<p>second</p>")],
  "site.example/app.js": () => [200, { "content-type": "text/javascript" },
    "document.body.dataset.ran='yes'; fetch('/data', {method:'POST', body:'k=v'}).catch(()=>{}); fetch('http://cdn.example/lib').catch(()=>{});"],
  "site.example/data": () => [200, { "content-type": "application/json" }, '{"a":1}'],
  "site.example/pixel.png": () => [200, { "content-type": "image/png" }, "not really"],
  "site.example/file": () => [200, { "content-type": "application/octet-stream", "content-disposition": 'attachment; filename="notes.txt"' }, "the file's bytes"],
  "cdn.example/lib": () => [200, { "access-control-allow-origin": "*" }, "lib"],
  "other.example/": () => [200, {}, page("Other", "<p>elsewhere</p>")],
  "site.example/moved": () => [302, { location: "/two", "set-cookie": "sid=s1; Path=/; HttpOnly" }, ""],
  "site.example/away": () => [302, { location: "http://other.example/" }, ""],
  "site.example/inside": () => [302, { location: "http://127.0.0.1:1/admin" }, ""],
  "site.example/loop": () => [302, { location: "/loop" }, ""],
  "site.example/sub-inside": () => [200, {}, page("Sub", '<img src="/img-inside">')],
  "site.example/img-inside": () => [302, { location: "http://10.0.0.1/x" }, ""],
  "site.example/cross-img": () => [200, {}, page("Cross", '<img src="/img-away">')],
  "site.example/img-away": () => [302, { location: "http://cdn.example/lib", "set-cookie": "hop=1; Path=/" }, ""],
  "site.example/socket": () => [200, {}, page("Socket", "<script>new WebSocket('ws://site.example/live')</script>")],
  "site.example/popup": () => [200, {}, page("Popup", "<script>window.open('/two')</script>")],
  "site.example/sends-inside": () => [200, {}, page("Sends", "<script>setTimeout(()=>location.href='http://127.0.0.1:1/x',50)</script>")],
  "site.example/whoami": () => [200, {}, page("Who", "<p>who</p>")],
  "site.example/500": () => [500, {}, page("Broken", "broken")],
  "site.example/204": () => [204, {}, ""],
  "site.example/latin": () => [200, { "content-type": "text/html; charset=iso-8859-1" }, Buffer.from([60, 116, 105, 116, 108, 101, 62, 233, 60, 47, 116, 105, 116, 108, 101, 62])],
  "site.example/frames": () => [200, {}, page("Frames", '<iframe src="/two"></iframe><iframe src="http://other.example/"></iframe><iframe src="/away"></iframe>')],
  "site.example/form": () => [200, {}, page("Form", '<form method="post" action="/posted"><input name="a" value="é&="><button id="send">send</button></form>')],
  "site.example/posted": () => [200, {}, page("Posted", "<p>posted</p>")],
  "site.example/hops": () => [302, { location: "/hops2", "set-cookie": "h1=1; Path=/" }, ""],
  "site.example/hops2": () => [307, { location: "/hops3", "set-cookie": "h1=2; Path=/; Max-Age=60" }, ""],
  "site.example/hops3": () => [200, {}, page("Hops", "<p>end</p>")],
  "site.example/popup-inside": () => [200, {}, page("PopupInside", "<script>window.open('http://10.0.0.1/x')</script>")],
  "site.example/popup-moved": () => [200, {}, page("PopupMoved", "<script>window.open('/moved')</script>")],
  "site.example/popup-blank": () => [200, {}, page("PopupBlank", "<script>window.open('about:blank')</script>")],
  "site.example/dialog": () => [200, {}, page("Dialog", "<script>window.answer = [alert('a'), confirm('b'), prompt('c', 'd')]</script>")],
  "site.example/closes": () => [200, {}, page("Closes", "<script>window.open('/popup-closes')</script>")],
  "site.example/popup-closes": () => [200, {}, page("PopupCloses", "<script>setTimeout(()=>window.close(),20)</script>")],
  "site.example/worker": () => [200, {}, page("Worker", "<script>navigator.serviceWorker.register('/sw.js').then(()=>window.sw='yes',e=>window.sw='no')</script>")],
  "site.example/sw.js": () => [200, { "content-type": "text/javascript" }, "self.onfetch = () => {}"],
  "site.example/sockets": () => [200, {}, page("Sockets", "<script>window.seen=[];for (const u of ['ws://10.0.0.1/a','ws://site.example/b']) { const w = new WebSocket(u); w.onopen=()=>seen.push('open'); w.onclose=(e)=>seen.push([e.code,e.reason,e.wasClean]); }</script>")],
  "site.example/hash": () => [200, {}, page("Hash", "<button id=\"h\" onclick=\"location.hash='x'\">h</button><button id=\"p\" onclick=\"history.pushState({},'','/pushed')\">p</button>")],
  "site.example/slow": () => [200, {}, page("Slow", "<script>setTimeout(()=>fetch('/data'),200);setTimeout(()=>fetch('/data'),500)</script>")],
  "site.example/big": () => [200, { "content-type": "application/octet-stream", "content-disposition": "attachment" }, Buffer.alloc(3_000_001, "abc")],
  "site.example/file-inside": () => [302, { location: "http://10.0.0.1/x" }, ""],
  "site.example/named": () => [200, { "content-type": "application/octet-stream", "content-disposition": "attachment; filename=\"../../up.txt\"" }, "up"],
};

export function serve() {
  let log = [];
  const server = createServer((request, response) => {
    if (request.url === "/__log") {
      response.end(JSON.stringify(log.splice(0).sort()));
      return;
    }
    const host = (request.headers["x-host"] ?? request.headers.host ?? "").replace(/:80$/, "");
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const seen = ["authorization", "cookie", "x-token", "referer"]
        .filter((name) => request.headers[name] !== undefined)
        .map((name) => `${name}=${request.headers[name]}`);
      if (!request.url.endsWith("favicon.ico")) {
        log.push([request.method, host + request.url, ...seen, Buffer.concat(chunks).toString()].join(" "));
      }
      const made = pages[host + request.url.split("?")[0]];
      const [status, headers, body] = made ? made() : [404, {}, "no such page"];
      response.writeHead(status, { "content-type": "text/html; charset=utf-8", ...headers });
      response.end(body);
    });
  });
  return new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server)));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const server = await serve();
  console.log(server.address().port);
}
