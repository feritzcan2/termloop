import { readFile } from "node:fs/promises";

/// Reads a document the admin named on the command line, such as a Playbook.
export async function readTextFile(file: string): Promise<string> {
  return readFile(file, "utf8");
}
