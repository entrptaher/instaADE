import { DurableObject } from "cloudflare:workers";
import { Store } from "./store.mjs";
import { authorize, cursor, handle } from "./routes.mjs";

// Optional independent workspace. No sandbox credential or mount is required.
export class Workspace extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.store = new Store(
      {
        sql: (q, ...args) => ctx.storage.sql.exec(q, ...args).toArray(),
        tx: (fn) => ctx.storage.transactionSync(fn),
      },
      env.OWNER_KEY,
    );
  }
  async fetch(request) {
    if (request.headers.get("Upgrade")?.toLowerCase() === "websocket") {
      if (new URL(request.url).pathname !== "/sync/ws")
        return new Response(null, { status: 404 });
      try {
        const { auth } = authorize(this.store, request);
        const after = cursor(request);
        const [client, server] = Object.values(new WebSocketPair());
        server.accept();
        const stop = this.store.subscribe(
          auth,
          after,
          (event) => {
            if (event) server.send(JSON.stringify(event));
          },
          () => server.close(1000),
        );
        server.addEventListener("close", stop);
        server.addEventListener("error", stop);
        return new Response(null, { status: 101, webSocket: client });
      } catch {
        return new Response(null, { status: 401 });
      }
    }
    return handle(this.store, request);
  }
}
export default {
  fetch(request, env) {
    if (!/^[0-9a-f]{64}$/.test(env.OWNER_KEY || ""))
      return new Response(null, { status: 503 });
    return env.WORKSPACE.getByName("default").fetch(request);
  },
};
