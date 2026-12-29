/// An installation-local diagnostic reference, never a hardware ID or credential.
export function createUpdateDeviceRefReader(storage: {
  read(): Promise<string | null>;
  write(value: string): Promise<void>;
}, generate: () => string): () => Promise<string> {
  let pending: Promise<string> | undefined;
  return () => {
    pending ??= (async () => {
      const existing = await storage.read();
      if (existing) return existing;
      const value = generate();
      await storage.write(value);
      return value;
    })().catch((cause: unknown) => {
      pending = undefined;
      throw cause;
    });
    return pending;
  };
}
