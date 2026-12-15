@echo off
rem Sets ZH in the caller's environment when the development scripts' messages
rem should be Simplified Chinese: ALCOR_LOCALE, or else the Windows display
rem language (the user's, then the machine's), is Chinese. The rule of
rem console-language.mjs and of the application. Keep this file ASCII.
set "ZH="
set "ALCOR_UI=%ALCOR_LOCALE%"
if defined ALCOR_UI goto :decide
for /f "tokens=1,3" %%A in ('reg query "HKCU\Control Panel\Desktop" /s /f PreferredUILanguages /v 2^>nul') do (
  if /i "%%A"=="PreferredUILanguages" set "ALCOR_UI=%%B"
  if /i "%%A"=="MachinePreferredUILanguages" if not defined ALCOR_UI set "ALCOR_UI=%%B"
)
:decide
if /i "%ALCOR_UI:~0,2%"=="zh" set "ZH=1"
set "ALCOR_UI="
exit /b 0
