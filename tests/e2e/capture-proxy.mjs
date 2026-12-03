// Logging HTTP proxy for spec §16 criterion 3: put it between the browser and gitrs, do a real
// registration/login/password change in the UI, then search the log for the password.
//   node capture-proxy.mjs <listen-port> <upstream-port> <log-file>
//   node capture-proxy.mjs --check <log-file> <password>    (exit 1 if any form of it appears)
import http from "node:http";
import { appendFileSync, readFileSync } from "node:fs";

if (process.argv[2] === "--check") {
  const [, , , file, pw] = process.argv;
  const log = readFileSync(file);
  const forms = {
    plain: pw,
    base64: Buffer.from(pw).toString("base64"),
    base64url: Buffer.from(pw).toString("base64url"),
    hex: Buffer.from(pw).toString("hex"),
    urlencoded: encodeURIComponent(pw),
    form: encodeURIComponent(pw).replace(/%20/g, "+"),
    json: JSON.stringify(pw).slice(1, -1),
  };
  let found = false;
  for (const [k, v] of Object.entries(forms)) {
    if (log.includes(Buffer.from(v))) {
      console.log(`FOUND password as ${k}`);
      found = true;
    }
  }
  const requests = (log.toString().match(/^>>> /gm) || []).length;
  console.log(found ? "FAIL" : `ok - password absent from ${requests} captured requests (${log.length} bytes)`);
  process.exit(found ? 1 : 0);
}

const [listen, upstream, file] = process.argv.slice(2);
http
  .createServer((req, res) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => {
      const body = Buffer.concat(chunks);
      appendFileSync(file, Buffer.concat([Buffer.from(`>>> ${req.method} ${req.url}\n`), body, Buffer.from("\n")]));
      const up = http.request({ host: "127.0.0.1", port: Number(upstream), method: req.method, path: req.url, headers: req.headers }, (ur) => {
        res.writeHead(ur.statusCode, ur.headers);
        ur.pipe(res);
      });
      up.on("error", () => res.writeHead(502).end());
      up.end(body);
    });
  })
  .listen(Number(listen), "127.0.0.1");
