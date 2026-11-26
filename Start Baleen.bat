@echo off
setlocal
set "BALEEN_URL=http://127.0.0.1:7331/"

cd /d "%~dp0"

rem Reuse Baleen if it is already running.
powershell -NoProfile -Command "try { $response = Invoke-WebRequest -UseBasicParsing -Uri '%BALEEN_URL%' -TimeoutSec 2; if ($response.StatusCode -eq 200 -and $response.Content.Contains('Your files stay on this computer')) { exit 0 }; exit 1 } catch { exit 1 }" >nul 2>&1
if not errorlevel 1 goto openApp

if exist "%~dp0Cargo.toml" (
    where cargo >nul 2>&1
    if errorlevel 1 (
        echo This looks like the Baleen source project, but Cargo is not installed.
        echo Install Rust, or use a release folder containing baleen.exe instead.
        pause
        exit /b 1
    )
    start "Baleen server" /D "%~dp0" cmd /k cargo run
) else if exist "%~dp0baleen.exe" (
    start "Baleen server" "%~dp0baleen.exe"
) else (
    echo Could not find Cargo.toml or baleen.exe beside this launcher.
    echo Place it in the Baleen source folder or release folder.
    pause
    exit /b 1
)

echo Starting Baleen. Waiting for its local server...
for /l %%i in (1,1,90) do (
    powershell -NoProfile -Command "try { $response = Invoke-WebRequest -UseBasicParsing -Uri '%BALEEN_URL%' -TimeoutSec 2; if ($response.StatusCode -eq 200 -and $response.Content.Contains('Your files stay on this computer')) { exit 0 }; exit 1 } catch { exit 1 }" >nul 2>&1
    if not errorlevel 1 goto openApp
    timeout /t 1 /nobreak >nul
)

echo Baleen did not start within 90 seconds.
echo Check the Baleen server window for an error, then try again.
pause
exit /b 1

:openApp
start "" "%BALEEN_URL%"
endlocal