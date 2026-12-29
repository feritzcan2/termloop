import * as SecureStore from "expo-secure-store";
import { createUpdateDeviceRefReader } from "./update-device-ref";

const key = "termloop.update-device-ref";
export const readUpdateDeviceRef = createUpdateDeviceRefReader({
  read: () => SecureStore.getItemAsync(key),
  write: (value) => SecureStore.setItemAsync(key, value),
}, () => `phone-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 12)}`);
