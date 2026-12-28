import type { FastifyInstance } from "fastify";
import { API_PREFIX, ConnectSyncInput } from "@todocue/shared";
import type { Syncer } from "./syncer.js";

export { Syncer, SYNC_FILE } from "./syncer.js";

export function registerSync(app: FastifyInstance, syncer: Syncer): void {
  const path = `${API_PREFIX}/sync`;
  app.get(path, async () => syncer.snapshot());
  app.post(`${path}/connect`, async (request) => {
    await syncer.connect(ConnectSyncInput.parse(request.body));
    return syncer.snapshot();
  });
  app.post(`${path}/run`, async () => {
    await syncer.fresh();
    return syncer.snapshot();
  });
  app.post(`${path}/disconnect`, async () => {
    await syncer.disconnect();
    return syncer.snapshot();
  });
  app.delete(`${path}/devices/:id`, async (request) => {
    await syncer.removeDevice((request.params as { id: string }).id);
    return syncer.snapshot();
  });
}
