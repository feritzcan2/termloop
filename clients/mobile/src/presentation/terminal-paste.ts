export function terminalPasteBytes(message: string): Uint8Array {
  return new TextEncoder().encode(`\u001b[200~${safePasteText(message)}\u001b[201~`);
}

export function safePasteText(value: string): string {
  return value.replace(/\r\n?/g, "\n").replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, "�");
}
