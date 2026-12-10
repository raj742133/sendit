; Let SendIt receive connections from the same Wi-Fi / LAN only, on any network profile.
!macro NSIS_HOOK_POSTINSTALL
  nsExec::Exec 'netsh advfirewall firewall delete rule name="SendIt"'
  nsExec::Exec 'netsh advfirewall firewall add rule name="SendIt" dir=in action=allow program="$INSTDIR\${MAINBINARYNAME}.exe" enable=yes profile=any remoteip=LocalSubnet'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  nsExec::Exec 'netsh advfirewall firewall delete rule name="SendIt"'
!macroend
