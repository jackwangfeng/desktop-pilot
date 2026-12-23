@echo off
setlocal
cd /d "%~dp0"
if "%~1"=="" exit /b 2
set "kit=%~f1"
call "%ProgramFiles(x86)%\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" 10.0.26100.0 || exit /b 1
if not exist pkg mkdir pkg
set "inc=%kit%\Include\10.0.26100.0"
cl /nologo /std:c++17 /EHsc /MT /O2 /guard:cf /LD /DUNICODE /D_UNICODE /DUMDF_VERSION_MAJOR=2 /DUMDF_VERSION_MINOR=25 /DIDDCX_VERSION_MAJOR=1 /DIDDCX_VERSION_MINOR=4 /D_AMD64_ /I"%kit%\Include\wdf\umdf\2.25" /I"%inc%\um\iddcx\1.4" /I"%inc%\shared" Driver.cpp /link /guard:cf /out:pkg\PilotIddLab.dll /include:FxDriverEntryUm "%kit%\Lib\wdf\umdf\x64\2.25\WdfDriverStubUm.lib" "%kit%\Lib\10.0.26100.0\um\x64\iddcx\1.4\IddCxStub.lib" ntdll.lib dxgi.lib d3d11.lib avrt.lib ole32.lib user32.lib || exit /b 1
copy /y PilotIddLab.inf pkg\ >nul
"%kit%\bin\10.0.26100.0\x86\Inf2Cat.exe" /driver:pkg /os:10_X64
