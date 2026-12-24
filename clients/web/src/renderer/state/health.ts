import type { ServerHealthGetResult } from "@termloop/contract/current";

export type HealthSpan = "day" | "week";

export type HealthResult = Readonly<{ ok: true; value: ServerHealthGetResult }> | Readonly<{ ok: false; message: string }>;

/** Everyone signed in reads how the server does; nothing here changes it. */
export interface HealthPort {
  get(span: HealthSpan): Promise<HealthResult>;
}
