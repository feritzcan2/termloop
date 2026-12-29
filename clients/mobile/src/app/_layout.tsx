import { AppUpdateReceipts } from "@/platform/app-update-receipts";
import { useTheme } from "@/theme/context";
import { ThemeProvider } from "@/theme/provider";
import { appearancePreferences } from "@/platform/appearance-preferences";
import { terminalPreferencesStorage } from "@/platform/terminal-preferences";
import * as Sentry from "@sentry/react-native";
import { ErrorBoundary as ExpoErrorBoundary, Stack } from "expo-router";
import { StatusBar } from "expo-status-bar";
import { SafeAreaProvider } from "react-native-safe-area-context";

import { mobileRuntime } from "@/composition/mobile-runtime";
import { RuntimeProvider } from "@/composition/runtime-context";
import { ConnectionProvider } from "@/features/connection/connection-store";
import { NotificationCoordinator } from "@/features/notifications/notification-coordinator";
import { OverviewProvider } from "@/features/overview/overview-store";
import { TerminalPreferencesProvider } from "@/features/terminal/terminal-preferences";
import { WatchSyncCoordinator } from "@/features/watch/watch-sync-coordinator";
import { StewardVoiceDock } from "@/components/steward-voice-dock";
import { AppLifecycleProvider } from "@/platform/app-lifecycle";
import "@/platform/mobile-sentry";

// Render failures can bypass ErrorUtils in Fabric. Keep a retry surface and
// explicitly capture the error through Expo Router's supported Sentry boundary.
export const ErrorBoundary = Sentry.wrapExpoRouterErrorBoundary(ExpoErrorBoundary);

/// The native header is off for every route. Each screen renders its own 47pt header
/// so it can carry the Project selector and a compact right slot at the geometry the
/// legacy mobile client proved on a phone; the stack still owns navigation and the
/// iOS back gesture.
function RootLayout() {
  return <ThemeProvider preferences={appearancePreferences}><ThemedRootLayout /></ThemeProvider>;
}

function ThemedRootLayout() {
  const { color, mode } = useTheme();
  return (
    <SafeAreaProvider>
      <AppLifecycleProvider>
        <RuntimeProvider runtime={mobileRuntime}>
          <ConnectionProvider>
            <OverviewProvider>
              <TerminalPreferencesProvider storage={terminalPreferencesStorage}>
                <AppUpdateReceipts />
                <NotificationCoordinator />
                <WatchSyncCoordinator />
                <StatusBar style={mode === "dark" ? "light" : "dark"} />
                <Stack
                  screenOptions={{
                    headerShown: false,
                    contentStyle: { backgroundColor: color.bgApp },
                  }}
                >
                  <Stack.Screen name="index" />
                  <Stack.Screen name="force-update" />
                  <Stack.Screen name="settings" />
                  <Stack.Screen name="terminal-settings" />
                  <Stack.Screen name="pair" options={{ presentation: "modal" }} />
                  <Stack.Screen name="project/[projectId]" />
                  <Stack.Screen name="task/[taskId]" />
                  <Stack.Screen name="workflows/[projectId]" />
                  <Stack.Screen name="launch/[taskId]" options={{ presentation: "modal" }} />
                  <Stack.Screen name="share" />
                  <Stack.Screen name="steward/[projectId]" />
                  <Stack.Screen name="session/[sessionId]" />
                </Stack>
                <StewardVoiceDock />
              </TerminalPreferencesProvider>
            </OverviewProvider>
          </ConnectionProvider>
        </RuntimeProvider>
      </AppLifecycleProvider>
    </SafeAreaProvider>
  );
}

export default Sentry.wrap(RootLayout);
