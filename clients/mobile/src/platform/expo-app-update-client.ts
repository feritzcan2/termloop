import * as Sentry from "@sentry/react-native";
import { logMobileAppUpdate } from "./mobile-sentry";
import * as Updates from "expo-updates";

import type { AppUpdateClient } from "./app-update";

/// Native Expo Updates stays behind this platform adapter so the force-update
/// policy remains executable in the Node test environment.
export const expoAppUpdateClient: AppUpdateClient = {
  get enabled() { return Updates.isEnabled; },
  async fetch() {
    const result = await Updates.fetchUpdateAsync();
    if (result.isNew) {
      await logMobileAppUpdate("download_completed", { downloadedUpdateId: result.manifest.id });
      await Sentry.flush().catch(() => false);
    }
    return result;
  },
  reload: () => Updates.reloadAsync(),
};
