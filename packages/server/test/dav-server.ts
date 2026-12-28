import http from "node:http";
import type { AddressInfo } from "node:net";

/** The little of WebDAV that syncing uses, strict where real servers are. Also run by crates/todocue-server/test. */
export async function davServer(options: { user: string; password: string }) {
  const files = new Map<string, { body: Buffer; tag: number; at: number }>();
  const folders = new Set(["/dav"]);
  const requests: string[] = [];
  const state = { status: 0, full: false };
  let tags = 0;
  const server = http.createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      const method = request.method!, url = decodeURIComponent(request.url!), at = url.replace(/\/$/, "");
      requests.push(`${method} ${url}`);
      const answer = (status: number, body: string | Buffer = "") => { response.writeHead(status); response.end(body); };
      if (state.status) return answer(state.status);
      if (request.headers.authorization !== `Basic ${Buffer.from(`${options.user}:${options.password}`).toString("base64")}`) return answer(401);
      const parent = at.slice(0, at.lastIndexOf("/"));
      if (method === "MKCOL") {
        if (folders.has(at)) return answer(405);
        if (!folders.has(parent)) return answer(409);
        folders.add(at);
        return answer(201);
      }
      if (method === "PROPFIND") {
        if (!folders.has(at)) return answer(404);
        const row = (href: string, props: string) => `<D:response><D:href>${encodeURI(href)}</D:href><D:propstat><D:prop>${props}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>`;
        const inside = [...files].filter(([name]) => name.startsWith(`${at}/`) && !name.slice(at.length + 1).includes("/"));
        return answer(207, `<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">${row(`${at}/`, "<D:resourcetype><D:collection/></D:resourcetype>")}${inside.map(([name, file]) =>
          row(name, `<D:getetag>&quot;${file.tag}&quot;</D:getetag><D:getlastmodified>${new Date(file.at).toUTCString()}</D:getlastmodified><D:getcontentlength>${file.body.length}</D:getcontentlength><D:resourcetype/>`)).join("")}</D:multistatus>`);
      }
      const found = files.get(at);
      if (method === "GET") return found ? answer(200, found.body) : answer(404);
      if (method === "DELETE") return answer(files.delete(at) ? 204 : 404);
      if (method === "PUT") {
        if (state.full) return answer(507);
        if (!folders.has(parent)) return answer(409);
        if (request.headers["if-none-match"] === "*" && found) return answer(412);
        files.set(at, { body: Buffer.concat(chunks), tag: ++tags, at: Date.now() });
        return answer(found ? 204 : 201);
      }
      return answer(405);
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/dav/`, files, folders, requests, state,
    close: () => new Promise<void>((resolve) => { server.closeAllConnections(); server.close(() => resolve()); }),
  };
}
