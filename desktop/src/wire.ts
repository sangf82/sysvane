// What the core sends, as the `sysvane-wire` crate defines it. A Rust test fails when a field
// is added, removed or renamed on one side only. Keep one field per line, with no comments inside a type.

export type TempKind = "cpu" | "ccd" | "sensor";

export type DeviceId = "core" | "fake" | "lcd" | "rgb" | { monitor: number } | { fan: number } | { id: string };

export type ControlId =
  | "autostart"
  | "level"
  | "brightness"
  | "contrast"
  | "color_preset"
  | "red_gain"
  | "green_gain"
  | "blue_gain"
  | "profile"
  | "save_profile"
  | "scan"
  | "display_mode"
  | "keep_display_mode"
  | "orientation"
  | "gpu_brightness"
  | "gpu_contrast"
  | "gpu_gamma"
  | "gpu_red"
  | "gpu_green"
  | "gpu_blue"
  | "gpu_reset"
  | "identify"
  | "enable"
  | "carousel"
  | "carousel_themes"
  | "background"
  | "import_background"
  | "move_card"
  | "preview"
  | "take_control"
  | "rgb_scope"
  | "rgb_all"
  | "rgb_device"
  | "rgb_zone"
  | "battery_low_threshold"
  | "fan_mode"
  | "fan_curve"
  | { vcp: number }
  | { fan_speed: number }
  | { setting: string };

export type ControlValue = boolean | number | string;

export type DeviceStatus = "ok" | "failed";

export type ExtraKind = "range" | "list" | "toggle";

export type DeviceCapability = "lighting" | "fan" | "display" | "keyboard" | "mouse" | "headset" | "lcd" | "battery";

export type ConnectionState = "online" | "sleeping" | "disconnected";

export type BatteryKind = "keyboard" | "mouse" | "headset" | "controller" | "other";

export type ConnectionKind = "wireless24" | "bluetooth" | "wired" | "unknown";

export type BatteryStatus = "ok" | "sleeping" | "disconnected" | "unreadable";

export type RgbDirection = "forward" | "backward" | "left" | "right" | "up" | "down" | "clockwise" | "counter_clockwise";

export type FanKind = "pump" | "cpu_fan" | "chassis_fan";

export type FanMode = "bios" | "manual";

export type FanTempSource = "cpu" | "gpu" | "motherboard" | "coolant" | "unknown";

export type FanProfile = "silent" | "standard" | "turbo" | "full_speed";

// Protocol version, as `PROTOCOL` in the wire crate.
export const PROTOCOL = 12;

// Seconds between snapshots, as TICK in the wire crate.
export const TICK_S = 1;

export type Host = {
  name: string;
  os_version: string;
  kernel: string;
  arch: string;
  uptime_s: number;
  processes: number;
  threads: number;
  handles: number;
  admin: boolean;
  core_version: string;
  pawnio: boolean;
  log_dir: string;
  data_dir_error: string | null;
  quarantined_data_dir: string | null;
};

export type Cpu = {
  name: string;
  vendor: string;
  logical: number;
  physical: number | null;
  usage: number;
  cores: number[];
  mhz: number | null;
  base_mhz: number | null;
};

export type Mem = {
  total: number;
  used: number;
  available: number;
  cached: number;
  swap_total: number;
  swap_used: number;
  commit_used: number;
  commit_limit: number;
  paged_pool: number;
  nonpaged_pool: number;
};

export type Disk = {
  mount: string;
  name: string;
  fs: string;
  kind: string;
  removable: boolean;
  used: number;
  total: number;
  read_bps: number;
  write_bps: number;
  active_pct: number | null;
  resp_ms: number | null;
};

export type Net = {
  name: string;
  mac: string;
  ips: string[];
  mtu: number;
  rx_bps: number;
  tx_bps: number;
  rx_total: number;
  tx_total: number;
};

export type Temp = {
  label: string;
  celsius: number;
  kind: TempKind;
};

export type Gpu = {
  name: string;
  vendor: string;
  integrated: boolean;
  driver: string | null;
  util: number;
  mem_used: number;
  mem_total: number;
  temp_c: number | null;
  power_w: number | null;
  power_limit_w: number | null;
  clock_gr_mhz: number | null;
  clock_mem_mhz: number | null;
  fan_pct: number | null;
  fan_rpm: number | null;
  enc_util: number | null;
  dec_util: number | null;
  pcie_gen: number | null;
  pcie_width: number | null;
};

export type Proc = {
  pid: number;
  ppid: number | null;
  name: string;
  user: string | null;
  cpu: number;
  mem: number;
  virt: number;
  read_bps: number;
  write_bps: number;
  start: number | null;
  run_s: number | null;
  exe: string | null;
  cmd: string;
};

export type Control = {
  id: ControlId;
  value: ControlValue;
};

/** A generic monitor setting; its value is the control with id { vcp: code }. */
export type Extra = {
  code: number;
  key: string | null;
  label: string;
  kind: ExtraKind;
  values: number[];
  choices: string[];
  min: number | null;
  max: number | null;
  step: number | null;
  unit: string | null;
  read_only: boolean;
};

export type Device = {
  id: DeviceId;
  name: string;
  model: string | null;
  status: DeviceStatus;
  error: string | null;
  controls: Control[];
  profiles: string[];
  modes: string[];
  presets: number[];
  extras: Extra[];
  cards: LcdCard[];
  busy: boolean;
  rgb_devices: RgbDevice[];
  fans: FanHeader[];
  capabilities: DeviceCapability[];
  connection: ConnectionState;
  stable: boolean;
  parent: DeviceId | null;
};
export type LcdCard = {
  kind: string;
  x: number;
  y: number;
  size: number;
  w: number;
  h: number;
  label: string;
};

export type RgbDevice = {
  index: number;
  name: string;
  modes: string[];
  mode: string;
  color: string;
  brightness: number;
  speed: number | null;
  direction: RgbDirection | null;
  mode_caps: RgbModeCaps[];
  zones: RgbZone[];
};

export type RgbModeCaps = {
  mode: string;
  color: boolean;
  speed: boolean;
  direction: boolean;
  brightness: boolean;
  per_zone: boolean;
};

export type RgbZone = {
  index: number;
  name: string;
  led_count: number;
  mode: string;
  color: string;
  speed: number | null;
  direction: RgbDirection | null;
  brightness: number;
};

export type BatteryDevice = {
  id: string;
  name: string;
  kind: BatteryKind;
  connection: ConnectionKind;
  status: BatteryStatus;
  percent: number | null;
  charging: boolean | null;
  read_at_s: number | null;
  low_threshold_pct: number;
};

export type FanCurvePoint = {
  temp_c: number;
  duty_pct: number;
};

export type FanHeader = {
  id: number;
  name: string;
  kind: FanKind;
  rpm: number | null;
  duty_pct: number | null;
  mode: FanMode | null;
  temp_source: FanTempSource;
  min_duty_pct: number;
  profile: FanProfile | null;
  curve: FanCurvePoint[];
  write_denied_reason: string | null;
};

export type Snapshot = {
  protocol: number;
  host: Host;
  cpu: Cpu;
  mem: Mem;
  disks: Disk[];
  nets: Net[];
  gpus: Gpu[];
  temps: Temp[];
  processes: Proc[];
  devices: Device[];
  batteries: BatteryDevice[];
};
