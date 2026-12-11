@echo off
setlocal enabledelayedexpansion
title Uninstall BaD (Batch Audio Downloader)
echo.
echo  =========================================================
echo   Uninstall BaD (Batch Audio Downloader)
echo  =========================================================
echo.
echo  Closing running instances...
taskkill /F /IM "bad-audio-downloader.exe" >nul 2>&1

echo  Locating installed MSI package...
set "PROD_CODE="
for /f "usebackq delims=" %%I in (`powershell -NoProfile -Command "$paths = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*','HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'); $app = Get-ItemProperty $paths -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'BaD' } | Select-Object -First 1; if ($app) { $app.PSChildName }"`) do (
    set "PROD_CODE=%%I"
)

if defined PROD_CODE (
    echo  Found ProductCode: !PROD_CODE!
    echo  Launching Windows Installer uninstaller...
    msiexec.exe /x "!PROD_CODE!" /qb
    if errorlevel 1 (
        echo.
        echo  Uninstall cancelled or failed ^(exit code %errorlevel%^).
        pause
        exit /b %errorlevel%
    )
) else (
    echo  MSI registry entry not found. Application may already be uninstalled.
)

echo.
set /p "CLEAN_CFG=Remove saved settings and queue history (%APPDATA%\com.binnn.bad)? [Y/N]: "
if /I "!CLEAN_CFG!"=="Y" (
    if exist "%APPDATA%\com.binnn.bad" (
        rmdir /s /q "%APPDATA%\com.binnn.bad"
        echo  Removed settings and history.
    )
)

echo.
echo  Done. Your downloaded files in Documents\BaD were kept safe.
echo.
pause
endlocal
