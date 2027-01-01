// What the sidebar's selection can be besides a device, as on the Mac (`DeviceID.noDevicesRow`
// and `DeviceListModel.selection`).

/**
 * The "No devices" row under Devices when no real device is connected: selectable, but not a
 * device. Selecting it shows Connect a Device, as choosing nothing does.
 */
export const NO_DEVICES_ROW = 'tether.no-devices';

/**
 * Whether choosing this row is kept for the next visit. Like the Mac, only devices are: choosing
 * the "No devices" row leaves the device chosen before it to come back to.
 */
export function remembersSelection(id: string): boolean {
  return id !== NO_DEVICES_ROW;
}

/**
 * Whether the stage shows Connect a Device: Tether lists devices but none of them is chosen,
 * whether the "No devices" row is, nothing is, or the chosen device has gone. The Mac shows it
 * whenever no device is selected; with no devices at all the page keeps its own message, since
 * the sidebar then has no row to choose either.
 */
export function showsConnectDevice(deviceCount: number, hasSelectedDevice: boolean): boolean {
  return deviceCount > 0 && !hasSelectedDevice;
}

/** Connect a Device's title and text, as the Mac's ConnectDeviceView has them. */
export const CONNECT_DEVICE = {
  title: 'Connect a Device',
  text: 'Plug in an iPhone, iPad or Android device, unlock it and trust this Mac when it asks.\n'
    + 'To use a simulator or emulator instead, add one with the + button.',
} as const;

/** The same for a host on Linux, which has simulators only. */
export const CHOOSE_SIMULATOR = {
  title: 'Choose a Simulator',
  text: 'Choose a simulator in the sidebar, or add one with the + button.',
} as const;
