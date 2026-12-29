import { useEffect, useRef } from "react";
import { useUpdates } from "expo-updates";
import { logMobileAppUpdate } from "./mobile-sentry";

/// Observes native background downloads as well as manual update checks.
/// A download is not proof of activation: runtime_initialized reports that separately.
export function AppUpdateReceipts() {
  const { downloadedUpdate } = useUpdates();
  const reported = useRef<string | undefined>(undefined);
  const updateId = downloadedUpdate?.type === "new" ? downloadedUpdate.updateId : undefined;
  useEffect(() => {
    if (updateId === undefined || reported.current === updateId) return;
    reported.current = updateId;
    logMobileAppUpdate("download_completed", { downloadedUpdateId: updateId });
  }, [updateId]);
  return null;
}
