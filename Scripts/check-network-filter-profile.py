"""Preflight a decoded network filter profile before either executable is signed."""
import datetime
import plistlib
import sys


def check_profile(profile, team, identifier, provider):
    # plistlib reads plist dates as naive UTC by default.
    now = datetime.datetime.now(datetime.timezone.utc).replace(tzinfo=None)
    teams = profile["TeamIdentifier"]
    if profile["ExpirationDate"] <= now or not isinstance(teams, list) or team not in teams:
        return False
    rights = profile["Entitlements"]
    if profile.get("ProvisionedDevices") or rights.get("com.apple.security.get-task-allow"):
        return False
    if rights.get("com.apple.developer.team-identifier", team) != team:
        return False
    if rights["com.apple.application-identifier"] != f"{team}.{identifier}":
        return False
    filters = rights["com.apple.developer.networking.networkextension"]
    if not isinstance(filters, list) or "content-filter-provider-systemextension" not in filters:
        return False
    install = rights.get("com.apple.developer.system-extension.install")
    if identifier != provider and install is not True:
        return False
    # A team-prefixed macOS group can be unrestricted. Check it if the profile limits groups.
    groups = rights.get("com.apple.security.application-groups")
    if groups is None:
        return True
    allowed = ("*", f"{team}.*", f"{team}.{provider}")
    return isinstance(groups, list) and any(group in allowed for group in groups)


if __name__ == "__main__":
    profile = plistlib.loads(sys.stdin.buffer.read())
    sys.exit(0 if check_profile(profile, *sys.argv[1:]) else 1)
