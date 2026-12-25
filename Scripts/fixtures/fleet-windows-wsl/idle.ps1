# Shows when Windows ends a distribution whose services still run, and whether a scheduled task
# keeps it and brings it back, in each of the ways a task can sign in.
$name = $env:DISTRIBUTION
$start = Get-Date
function Say([string] $text) { '{0,5:n0} s  {1}' -f ((Get-Date) - $start).TotalSeconds, $text }
function Running { [bool] ((wsl --list --running --quiet) -contains $name) }
# Asking for the state does not start the distribution.
function Wait-State([bool] $wanted, [int] $seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Running) -ne $wanted -and (Get-Date) -lt $end) { Start-Sleep 2 }
    if ((Running) -eq $wanted) { "yes" } else { "no, not within $seconds s" }
}

wsl --shutdown
wsl -d $name -u root --exec systemd-run --quiet --unit=fleet-probe sleep infinity
Say "a system unit runs, and no program that Windows started"
Say "the distribution ends by itself: $(Wait-State $false 120)"

foreach ($logon in 'S4U', 'Interactive') {
    $task = 'Tether Fleet probe'
    $action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\wsl.exe" `
        -Argument "--distribution $name --exec sleep infinity"
    $triggers = @(
        New-ScheduledTaskTrigger -AtStartup
        New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) -RepetitionInterval (New-TimeSpan -Minutes 1)
    )
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew `
        -StartWhenAvailable -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    $principal = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType $logon
    Register-ScheduledTask -TaskName $task -Action $action -Trigger $triggers -Settings $settings `
        -Principal $principal -Force | Out-Null
    Start-ScheduledTask -TaskName $task
    Say "$logon task started; the distribution runs: $(Wait-State $true 60)"
    Start-Sleep 45
    Say "$logon after 45 s it still runs: $(Running)"
    Say "$logon task: $((Get-ScheduledTask $task).State), result $((Get-ScheduledTaskInfo $task).LastTaskResult)"
    wsl --terminate $name
    Say "$logon terminated; runs: $(Running)"
    Say "$logon it is back by itself: $(Wait-State $true 150)"
    Say "$logon task: $((Get-ScheduledTask $task).State), result $((Get-ScheduledTaskInfo $task).LastTaskResult)"
    wsl --list --verbose
    Stop-ScheduledTask -TaskName $task
    Unregister-ScheduledTask -TaskName $task -Confirm:$false
    wsl --shutdown
}
exit 0
