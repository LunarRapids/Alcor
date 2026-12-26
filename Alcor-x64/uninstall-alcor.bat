@echo off
chcp 65001 >nul
setlocal EnableExtensions EnableDelayedExpansion

:: =====================================================================
:: Alcor Full Uninstall & Service Cleanup Script (Auto-detects ZH / EN)
:: =====================================================================

set "IS_ZH=0"
set "UI_LANG="
for /f "tokens=3" %%L in ('reg query "HKCU\Control Panel\Desktop" /v PreferredUILanguages 2^>nul ^| findstr /I "PreferredUILanguages"') do set "UI_LANG=%%L"
if defined UI_LANG (
    echo !UI_LANG! | findstr /B /I "zh-CN zh-Hans zh-SG" >nul && set "IS_ZH=1"
) else (
    for /f "tokens=3" %%L in ('reg query "HKLM\SYSTEM\CurrentControlSet\Control\Nls\Language" /v InstallLanguage 2^>nul ^| findstr /I "InstallLanguage"') do (
        if /I "%%L"=="0804" set "IS_ZH=1"
        if /I "%%L"=="1004" set "IS_ZH=1"
    )
)

if "!IS_ZH!"=="1" (
    set "M_UAC=正在请求管理员权限以彻底卸载 Alcor 并释放系统权限..."
    set "M_TITLE=  Alcor 一键彻底卸载与服务权限清理工具"
    set "M_S1=[1/6] 正在停止所有 Alcor 相关进程..."
    set "M_S2=[2/6] 正在停止并删除 Alcor 特权服务..."
    set "M_SVC=      - 正在停止并删除服务:"
    set "M_S3=[3/6] 正在恢复系统原生任务管理器 (清除 IFEO 替换)..."
    set "M_S4=[4/6] 正在接管并清理受保护的 Alcor 服务目录..."
    set "M_DIR=      - 正在移除目录:"
    set "M_S5=[5/6] 正在清理 Alcor 开机启动项、计划任务与注册表记录..."
    set "M_S6=[6/6] 正在清理快捷方式与临时更新文件..."
    set "M_DONE=  Alcor 进程、特权服务、任务管理器替换、注册表与开机启动项均已彻底清理！"
    set "M_NOTE1=  注：程序目录内的 data（设置/预设/缓存/故障与卡顿追踪）及录制的视频、截图默认保留；"
    set "M_NOTE2=      如需彻底重置配置，可手动删除程序所在目录中的 data 文件夹。"
) else (
    set "M_UAC=Requesting administrator privileges to cleanly uninstall Alcor and release system permissions..."
    set "M_TITLE=  Alcor Full Uninstall & Service Cleanup Utility"
    set "M_S1=[1/6] Stopping all running Alcor processes..."
    set "M_S2=[2/6] Stopping and removing Alcor privileged services..."
    set "M_SVC=      - Stopping and deleting service:"
    set "M_S3=[3/6] Restoring native Windows Task Manager (clearing IFEO debugger)..."
    set "M_S4=[4/6] Taking ownership and removing protected Alcor service directories..."
    set "M_DIR=      - Removing directory:"
    set "M_S5=[5/6] Removing Alcor startup entries, scheduled tasks, and registry keys..."
    set "M_S6=[6/6] Cleaning up shortcuts and temporary update files..."
    set "M_DONE=  All Alcor processes, services, Task Manager replacement, registry keys, and startup tasks have been removed!"
    set "M_NOTE1=  Note: Your local 'data' folder (settings/presets/cache/fault & stutter traces), videos, and screenshots are preserved by default."
    set "M_NOTE2=        Delete the 'data' folder beside alcor.exe if you also want a complete reset."
)

:: 1. Request administrator privileges if not already elevated
net session >nul 2>&1
if %errorlevel% neq 0 (
    echo !M_UAC!
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs" >nul 2>&1
    if !errorlevel! neq 0 (
        mshta "vbscript:CreateObject(""Shell.Application"").ShellExecute(""%~f0"","""","""",""runas"",1)(window.close)"
    )
    exit /b
)

echo.
echo ================================================================
echo !M_TITLE!
echo ================================================================
echo.

echo !M_S1!
logman stop AlcorStutterDeepTrace -ets >nul 2>&1
logman stop AlcorPresentFps -ets >nul 2>&1
for %%P in (alcor.exe alcor-service.exe alcor-taskmgr-launcher.exe alcor-taskmgr-ui.exe alcor-admin.exe alcor-launcher.exe) do (
    taskkill /F /T /IM %%P >nul 2>&1
)
powershell -NoProfile -Command "Get-CimInstance Win32_Process -ErrorAction SilentlyContinue | Where-Object { $_.ExecutablePath -like '*\Alcor Privileged\*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }" >nul 2>&1
timeout /t 1 /nobreak >nul

echo !M_S2!
for %%S in (AlcorPrivileged AlcorPrivilegedDev AlcorService) do (
    sc query "%%S" >nul 2>&1
    if !errorlevel! equ 0 (
        echo !M_SVC! %%S
        sc stop "%%S" >nul 2>&1
        timeout /t 1 /nobreak >nul
        sc delete "%%S" >nul 2>&1
    )
)

echo !M_S3!
reg delete "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe" /v "Debugger" /f >nul 2>&1
reg delete "HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe" /v "Debugger" /f >nul 2>&1

echo !M_S4!
for %%D in (
    "%ProgramData%\Alcor"
    "%ProgramFiles%\Alcor Privileged"
) do (
    if exist %%D (
        echo !M_DIR! %%~D
        takeown /F %%D /R /D Y >nul 2>&1
        icacls %%D /grant *S-1-5-32-544:F /T /C /Q >nul 2>&1
        rmdir /S /Q %%D >nul 2>&1
    )
)

echo !M_S5!
for %%V in (Alcor AlcorEnhanced) do (
    reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run" /v "%%V" /f >nul 2>&1
    reg delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" /v "%%V" /f >nul 2>&1
    reg delete "HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Run" /v "%%V" /f >nul 2>&1
)
reg delete "HKCU\Software\Alcor" /f >nul 2>&1
for %%T in (Alcor-Autostart Alcor-Startup AlcorStartup Alcor-Privileged) do (
    schtasks /Delete /TN "%%T" /F >nul 2>&1
)
for /f "tokens=1 delims=," %%T in ('schtasks /Query /FO CSV /NH 2^>nul ^| findstr /I "dev.alcor.app"') do (
    schtasks /Delete /TN %%T /F >nul 2>&1
)

echo !M_S6!
set "START_LNK=%APPDATA%\Microsoft\Windows\Start Menu\Programs\Alcor.lnk"
if exist "%START_LNK%" del /F /Q "%START_LNK%" >nul 2>&1
set "INSTALL_EXE=%LOCALAPPDATA%\Alcor\alcor.exe"
if exist "%INSTALL_EXE%" del /F /Q "%INSTALL_EXE%" >nul 2>&1
for /d %%U in ("%TEMP%\alcor-update-*") do rmdir /S /Q "%%~U" >nul 2>&1
for /d %%R in ("%TEMP%\alcor-rec-*") do rmdir /S /Q "%%~R" >nul 2>&1

echo.
echo ================================================================
echo !M_DONE!
echo !M_NOTE1!
echo !M_NOTE2!
echo ================================================================
echo.
pause
endlocal
