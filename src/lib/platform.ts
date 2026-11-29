import { api } from "./api";
import { res, useResource } from "./store";

const platformResource = res(() => api.platformCapabilities());

/** Capabilities come from the native binary, never from the browser user agent. */
export function usePlatform() {
  return useResource("platform", platformResource).data;
}

/**
 * 是不是 macOS。读数没到（或读失败）时按 Windows 算：
 * Windows 界面必须跟并线前一模一样，不能先闪一下 Mac 的版本。
 */
export function useIsMac(): boolean {
  return usePlatform()?.os === "macos";
}

/** 有没有系统执行锁。读数没到时按「有」算，理由同上。 */
export function useSystemLock(): boolean {
  return usePlatform()?.system_execution_lock !== false;
}
