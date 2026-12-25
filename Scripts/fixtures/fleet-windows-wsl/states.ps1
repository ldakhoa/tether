# Puts WSL into the states a doctor has to tell apart, one after the other, and shows each.
$name = $env:DISTRIBUTION
$facts = '/opt/fleet-check/Scripts/fixtures/fleet-windows-wsl/facts.sh'
$config = "$env:USERPROFILE\.wslconfig"

'=== nested virtualization off and WSL''s own memory limit'
Set-Content $config "[wsl2]`nnestedVirtualization=false"
wsl --shutdown
Start-Sleep 8
wsl -d $name --cd '~' --exec bash $facts

'=== no systemd'
Set-Content $config "[wsl2]`nmemory=12GB"
wsl -d $name -u root --exec sed -i s/systemd=true/systemd=false/ /etc/wsl.conf
wsl --shutdown
Start-Sleep 8
wsl -d $name --cd '~' --exec bash $facts

'=== WSL 1'
wsl --import Old "$env:RUNNER_TEMP\old" "$env:RUNNER_TEMP\empty.tar" --version 1
wsl --list --verbose
wsl -d Old -u root --cd $env:RUNNER_TEMP --exec sh -c 'mkdir -p /opt/fleet-check && tar -xzf fleet.tar.gz -C /opt/fleet-check --no-same-owner'
wsl -d Old -u root --cd '~' --exec bash $facts
exit 0
