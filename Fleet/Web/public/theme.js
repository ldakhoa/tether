// Runs before the body can paint, including on the sign-in and Watch pages.
try {
  const theme = localStorage.getItem('tether.fleet.theme');
  if (theme === 'light' || theme === 'dark') document.documentElement.dataset.fleetTheme = theme;
} catch {
  // Browsers can disable storage. Keep following the system.
}
