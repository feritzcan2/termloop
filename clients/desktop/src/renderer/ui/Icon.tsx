import type { ReactNode, SVGProps } from "react";
import geminiIcon from "../../assets/gemini.svg";

export type IconName =
  | "add" | "agent" | "arrowLeft" | "arrowRight" | "claude" | "codex" | "opencode" | "gemini" | "fileGear" | "fileText"
  | "chevronDown" | "circle" | "close" | "collapseAll" | "copy" | "edit" | "external" | "focus" | "folder" | "grip"
  | "history" | "link" | "mcp" | "more" | "panelDown" | "panelRight" | "play" | "search" | "settings" | "stop" | "task" | "terminal"
  | "archive" | "branch" | "fork" | "reopen" | "restart" | "sparkles" | "star" | "trash"
  | "alert" | "power" | "bell" | "monitor" | "palette" | "phone" | "download" | "upload" | "minus" | "undo" | "check" | "unfocus" | "layers" | "pin";

export function Icon({ name, ...props }: SVGProps<SVGSVGElement> & { name: IconName }) {
  const brandIcon = name === "claude" || name === "codex" || name === "opencode";
  return (
    <svg viewBox={brandIcon ? "0 0 24 24" : "0 0 20 20"} aria-hidden="true" {...props}>
      {paths[name]}
    </svg>
  );
}

export function agentIconName(agentId: string): IconName {
  if (agentId === "claude" || agentId === "codex" || agentId === "opencode" || agentId === "gemini") return agentId;
  return "agent";
}

const paths: Record<IconName, ReactNode> = {
  gemini: <image href={geminiIcon} x="1" y="1" width="18" height="18" />,
  pin: <><path d="M7 3.5h6M8 3.5v5L5.5 12h9L12 8.5v-5M10 12v5" /></>,
  add: <><path d="M10 4v12M4 10h12" /></>,
  layers: <><path d="m10 3.5 6.5 3.25L10 10 3.5 6.75z" /><path d="m3.5 10 6.5 3.25L16.5 10" /><path d="m3.5 13.25 6.5 3.25 6.5-3.25" /></>,
  download: <><path d="M10 3.5v9M6 8.5l4 4 4-4" /><path d="M4 15.5h12" /></>,
  upload: <><path d="M10 12.5v-9M6 7.5l4-4 4 4" /><path d="M4 15.5h12" /></>,
  minus: <><path d="M4 10h12" /></>,
  undo: <><path d="M7.5 5 4 8.5 7.5 12" /><path d="M4 8.5h7.5a4.5 4.5 0 0 1 0 9H9" /></>,
  check: <><path d="m4 10.5 4 4 8-9" /></>,
  alert: <><path d="M10 3 17.5 16.5h-15z" /><path d="M10 8v4" /><circle cx="10" cy="14.2" r=".6" fill="currentColor" stroke="none" /></>,
  power: <><path d="M10 3v6.5" /><path d="M6.2 5.6a6 6 0 1 0 7.6 0" /></>,
  bell: <><path d="M5 13.5V9a5 5 0 0 1 10 0v4.5l1.5 2h-13zM8.2 17.5a2 2 0 0 0 3.6 0" /></>,
  monitor: <><rect x="2.5" y="3.5" width="15" height="10" rx="1.5" /><path d="M7 17h6M10 13.5V17" /></>,
  palette: <><path d="M10 2.5a7.5 7.5 0 0 0 0 15c1.2 0 1.8-.8 1.8-1.6 0-1.2-1-1.4-1-2.4 0-.8.6-1.4 1.5-1.4h1.9a3.3 3.3 0 0 0 3.3-3.3c0-3.4-3.4-6.3-7.5-6.3z" /><circle cx="6.5" cy="9" r=".9" fill="currentColor" stroke="none" /><circle cx="9" cy="6" r=".9" fill="currentColor" stroke="none" /><circle cx="12.8" cy="6.8" r=".9" fill="currentColor" stroke="none" /></>,
  phone: <><rect x="5.5" y="2.5" width="9" height="15" rx="2" /><path d="M9 15h2" /></>,
  archive: <><path d="M3 6h14v11H3zM2.5 3h15v3h-15zM7 10h6" /></>,
  branch: <><circle cx="6" cy="4" r="2" /><circle cx="6" cy="16" r="2" /><circle cx="14" cy="8" r="2" /><path d="M6 6v8M8 12c3 0 6-1 6-2V10" /></>,
  claude: <path fill="currentColor" stroke="none" d="m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z" />,
  codex: <path fill="currentColor" stroke="none" d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z" />,
  opencode: <><path fill="currentColor" fillRule="evenodd" stroke="none" d="M18 19.5H6v-15h12v15ZM15 7.5H9v9h6v-9Z" /><path fill="currentColor" opacity=".35" stroke="none" d="M9 10.5h6v6H9z" /></>,
  agent: <><rect x="4" y="5" width="12" height="10" rx="3" /><path d="M7 9h.01M13 9h.01M7.5 12h5M10 2.5V5" /></>,
  arrowLeft: <><path d="m12.5 5-5 5 5 5" /></>,
  arrowRight: <><path d="m7.5 5 5 5-5 5" /></>,
  chevronDown: <><path d="m6 8 4 4 4-4" /></>,
  circle: <><circle cx="10" cy="10" r="5" /></>,
  close: <><path d="m5 5 10 10M15 5 5 15" /></>,
  collapseAll: <><path d="m6 4 4 4 4-4M6 16l4-4 4 4" /></>,
  copy: <><rect x="6" y="6" width="10" height="10" rx="2" /><path d="M4 13H3.5A1.5 1.5 0 0 1 2 11.5v-8A1.5 1.5 0 0 1 3.5 2h8A1.5 1.5 0 0 1 13 3.5V4" /></>,
  edit: <><path d="m12.5 4.5 3 3-8.5 8.5-3.5.5.5-3.5zM11 6l3 3" /></>,
  external: <><path d="M11 4h5v5M15.5 4.5 9 11M14 11.5V16H4V6h4.5" /></>,
  fileGear: <><path d="M5 2.5h6l4 4V17H5zM11 2.5v4h4" /><circle cx="10" cy="12" r="2" /><path d="M10 8.8v1M10 14v1M6.8 12h1M12.2 12h1M7.8 9.8l.7.7M11.5 13.5l.7.7M12.2 9.8l-.7.7M8.5 13.5l-.7.7" /></>,
  fileText: <><path d="M5 2.5h6l4 4V17H5zM11 2.5v4h4M7.5 10h5M7.5 13h5" /></>,
  play: <><path d="M7 4.6v10.8L15.4 10z" /></>,
  focus: <><path d="M7 3H3v4M13 3h4v4M17 13v4h-4M7 17H3v-4" /></>,
  unfocus: <><path d="M3 7h4V3M17 7h-4V3M17 13h-4v4M3 13h4v4" /></>,
  fork: <><circle cx="5" cy="4" r="2" /><circle cx="15" cy="7" r="2" /><circle cx="15" cy="15" r="2" /><path d="M5 6v5c0 2 2 4 4 4h4M7 9h2c2 0 4-2 4-4" /></>,
  folder: <><path d="M2.5 6.5h6l1.5-2h7.5v11h-15z" /></>,
  grip: <><circle cx="7" cy="6" r=".8" fill="currentColor" stroke="none" /><circle cx="13" cy="6" r=".8" fill="currentColor" stroke="none" /><circle cx="7" cy="10" r=".8" fill="currentColor" stroke="none" /><circle cx="13" cy="10" r=".8" fill="currentColor" stroke="none" /><circle cx="7" cy="14" r=".8" fill="currentColor" stroke="none" /><circle cx="13" cy="14" r=".8" fill="currentColor" stroke="none" /></>,
  history: <><path d="M3.5 9.8a6.5 6.5 0 1 0 2-4.7" /><path d="M3.5 4.2v4h4M10 6.5V10l2.4 1.6" /></>,
  link: <><path d="m8 12 4-4M6.5 13.5l-1 1a2.8 2.8 0 0 1-4-4l2-2a2.8 2.8 0 0 1 4 0M13.5 6.5l1-1a2.8 2.8 0 0 1 4 4l-2 2a2.8 2.8 0 0 1-4 0" /></>,
  mcp: <><circle cx="5" cy="10" r="2" /><circle cx="15" cy="5" r="2" /><circle cx="15" cy="15" r="2" /><path d="M7 10h3a3 3 0 0 0 3-3M10 10a3 3 0 0 1 3 3" /></>,
  more: <><circle cx="4.5" cy="10" r="1.1" fill="currentColor" stroke="none" /><circle cx="10" cy="10" r="1.1" fill="currentColor" stroke="none" /><circle cx="15.5" cy="10" r="1.1" fill="currentColor" stroke="none" /></>,
  panelDown: <><rect x="2.5" y="3" width="15" height="14" rx="2" /><path d="M2.5 10h15" /></>,
  panelRight: <><rect x="2.5" y="3" width="15" height="14" rx="2" /><path d="M10 3v14" /></>,
  reopen: <><path d="M5 6H2.5V3.5M3 6a7 7 0 1 1-.2 7" /></>,
  /// A three-quarter sweep with its own arrowhead, so the turn still reads as a
  /// direction at the 10px the run controls draw it.
  restart: <><path d="M16 10a6 6 0 1 1-2.1-4.6" /><path d="M16 3.2V6h-2.8" /></>,
  search: <><circle cx="8.5" cy="8.5" r="4.5" /><path d="m12 12 4 4" /></>,
  settings: <><circle cx="10" cy="10" r="3" /><path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4" /></>,
  sparkles: <><path d="M7 2.5 8.2 6 11.5 7 8.2 8 7 11.5 5.8 8 2.5 7 5.8 6zM14 10.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z" /></>,
  star: <><path d="m10 2.8 2.2 4.5 5 .7-3.6 3.5.9 5-4.5-2.4-4.5 2.4.9-5L2.8 8l5-.7z" /></>,
  stop: <><rect x="5" y="5" width="10" height="10" rx="1.5" /></>,
  task: <><rect x="3" y="3" width="14" height="14" rx="2" /><path d="m6 10 2.2 2.2L14 6.5" /></>,
  terminal: <><rect x="2.5" y="3.5" width="15" height="13" rx="2" /><path d="m5.5 7 2.5 2.5L5.5 12M10 12h4" /></>,
  trash: <><path d="M4.5 6h11l-.7 11H5.2zM3 6h14M7 6V3.5h6V6M8 9v5M12 9v5" /></>,
};
