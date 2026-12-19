@echo off
setlocal EnableExtensions

rem ===========================================================================
rem  yotei-vk - Build unificado (Windows x64, MSVC + CMake/Ninja + Cargo)
rem
rem  Uso: scripts\build.cmd [Debug^|Release^|--release] [--run]
rem    Debug      Configuracion por defecto (genera en build\).
rem    Release    Compila en Release (genera en build-release\ sin tocar Debug).
rem    --release  Alias de Release.
rem    --run      Ejecuta el ejecutable generado al terminar (smoke test).
rem
rem  Pasos: activar MSVC (vcvars64) -> configurar CMake+Ninja si falta
rem  build\build.ninja -> compilar -> cargo test --workspace -> [--run] smoke.
rem  Devuelve el exit code real si falla cualquier paso.
rem ===========================================================================

rem Captura la raiz ANTES de parsear argumentos: `shift` en cmd.exe tambien
rem desplaza %0, por lo que %~dp0 dejaria de apuntar al script tras un shift.
set "ROOT=%~dp0.."
for %%I in ("%ROOT%") do set "ROOT=%%~fI"

set "CONFIG=Debug"
set "CONFIG_SET=0"
set "RUN_SMOKE=0"

:parse_args
if "%~1"=="" goto :args_done
set "ARG=%~1"
if /I "%ARG%"=="Debug" goto :arg_debug
if /I "%ARG%"=="Release" goto :arg_release
if /I "%ARG%"=="--release" goto :arg_release
if /I "%ARG%"=="--run" goto :arg_run
if /I "%ARG%"=="-h" goto :usage
if /I "%ARG%"=="--help" goto :usage
if /I "%ARG%"=="/?" goto :usage
echo [ERROR] Argumento desconocido: %ARG%
goto :usage_error

:arg_debug
if "%CONFIG_SET%"=="1" goto :usage_error
set "CONFIG=Debug"
set "CONFIG_SET=1"
shift
goto :parse_args

:arg_release
if "%CONFIG_SET%"=="1" goto :usage_error
set "CONFIG=Release"
set "CONFIG_SET=1"
shift
goto :parse_args

:arg_run
set "RUN_SMOKE=1"
shift
goto :parse_args

:usage
echo Uso: scripts\build.cmd [Debug^|Release] [--run]
echo   Debug    Configuracion por defecto.
echo   Release  Compila en Release.
echo   --run    Ejecuta build\yotei_vk.exe al terminar (smoke test).
exit /b 0

:usage_error
echo Uso: scripts\build.cmd [Debug^|Release] [--run]
exit /b 2

:args_done
pushd "%ROOT%"
if errorlevel 1 exit /b 1

rem ---------------------------------------------------------------------------
rem 1) Localizar y activar vcvars64.bat (ruta de esta maquina + fallback vswhere)
rem ---------------------------------------------------------------------------
set "VCVARS=H:\Archivos de Programa\Visual Studio\Productos\VC\Auxiliary\Build\vcvars64.bat"
if exist "%VCVARS%" goto :vcvars_found
set "VSWHERE=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" set "VSWHERE=%ProgramFiles%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSWHERE%" goto :vcvars_missing
for /f "usebackq delims=" %%P in (`"%VSWHERE%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "VSINSTALL=%%P"
if defined VSINSTALL if exist "%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat" set "VCVARS=%VSINSTALL%\VC\Auxiliary\Build\vcvars64.bat"
if not exist "%VCVARS%" goto :vcvars_missing
goto :vcvars_found

:vcvars_missing
echo [ERROR] No se encontro vcvars64.bat ^(ni en la ruta conocida ni via vswhere^).
popd
exit /b 1

:vcvars_found
echo [build] Activando MSVC x64 con: %VCVARS%
call "%VCVARS%"
if errorlevel 1 goto :vcvars_fail
goto :vcvars_ok

:vcvars_fail
echo [ERROR] Fallo vcvars64.bat.
popd
exit /b 1

:vcvars_ok
rem ---------------------------------------------------------------------------
rem 2) Resolver herramientas (PATH -> rutas locales -> Program Files)
rem ---------------------------------------------------------------------------
set "CMAKE="
for /f "delims=" %%C in ('where cmake 2^>nul') do if not defined CMAKE set "CMAKE=%%C"
if not defined CMAKE if exist "H:\Archivos de Programa\CMake\bin\cmake.exe" set "CMAKE=H:\Archivos de Programa\CMake\bin\cmake.exe"
if not defined CMAKE if exist "%ProgramFiles%\CMake\bin\cmake.exe" set "CMAKE=%ProgramFiles%\CMake\bin\cmake.exe"
if defined CMAKE goto :cmake_ok
echo [ERROR] No se encontro cmake.exe.
popd
exit /b 1

:cmake_ok
set "NINJA="
for /f "delims=" %%N in ('where ninja 2^>nul') do if not defined NINJA set "NINJA=%%N"
if not defined NINJA if exist "H:\Archivos de Programa\Ninja\ninja.exe" set "NINJA=H:\Archivos de Programa\Ninja\ninja.exe"
if not defined NINJA if exist "%ProgramFiles%\Ninja\ninja.exe" set "NINJA=%ProgramFiles%\Ninja\ninja.exe"
if defined NINJA goto :ninja_ok
echo [ERROR] No se encontro ninja.exe.
popd
exit /b 1

:ninja_ok
set "CARGO="
for /f "delims=" %%R in ('where cargo 2^>nul') do if not defined CARGO set "CARGO=%%R"
if not defined CARGO if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if not defined CARGO if defined CARGO_HOME if exist "%CARGO_HOME%\bin\cargo.exe" set "CARGO=%CARGO_HOME%\bin\cargo.exe"
if defined CARGO goto :cargo_ok
echo [ERROR] No se encontro cargo.exe.
popd
exit /b 1

:cargo_ok
if defined VULKAN_SDK goto :vulkan_ok
if exist "H:\Archivos de Programa\Vulkan SDK" set "VULKAN_SDK=H:\Archivos de Programa\Vulkan SDK"
if defined VULKAN_SDK goto :vulkan_ok
echo [ERROR] VULKAN_SDK no esta definido; instala el Vulkan SDK 1.3+.
popd
exit /b 1

:vulkan_ok
rem ---------------------------------------------------------------------------
rem 2.5) Redireccion de caches y temporales a disco H: (protege disco C:)
rem ---------------------------------------------------------------------------
rem Si existe la unidad H:\, creamos la carpeta aislada _yotei_vk_cache con
rem runtime/ (pipelines.vkcache), build_tmp/ (TEMP/TMP para MSVC/Cargo) y
rem cargo_target/ (CARGO_TARGET_DIR) sin tocar Data\, SHA-256.txt ni el .pkg.
rem Nota: usamos goto en vez de bloque (...) para expandir %YOTEI_CACHE_ROOT%
rem correctamente sin requerir DelayedExpansion.
if not exist "H:\." goto :after_h_redirect
set "YOTEI_CACHE_ROOT=H:\PC Ports Rooms\PS5\Ghost of Yotei\_yotei_vk_cache"
if not exist "%YOTEI_CACHE_ROOT%" mkdir "%YOTEI_CACHE_ROOT%"
if not exist "%YOTEI_CACHE_ROOT%\runtime" mkdir "%YOTEI_CACHE_ROOT%\runtime"
if not exist "%YOTEI_CACHE_ROOT%\build_tmp" mkdir "%YOTEI_CACHE_ROOT%\build_tmp"
if not exist "%YOTEI_CACHE_ROOT%\cargo_target" mkdir "%YOTEI_CACHE_ROOT%\cargo_target"
set "TEMP=%YOTEI_CACHE_ROOT%\build_tmp"
set "TMP=%YOTEI_CACHE_ROOT%\build_tmp"
if not defined CARGO_TARGET_DIR set "CARGO_TARGET_DIR=%YOTEI_CACHE_ROOT%\cargo_target"
if not defined YOTEI_CACHE_DIR set "YOTEI_CACHE_DIR=%YOTEI_CACHE_ROOT%\runtime"
:after_h_redirect

echo [build] cmake : %CMAKE%
echo [build] ninja : %NINJA%
echo [build] cargo : %CARGO%
echo [build] VULKAN_SDK: %VULKAN_SDK%
if defined CARGO_TARGET_DIR echo [build] CARGO_TARGET_DIR: %CARGO_TARGET_DIR%
if defined TEMP echo [build] TEMP/TMP  : %TEMP%

rem ---------------------------------------------------------------------------
rem 3) Configurar CMake + Ninja en directorio aislado (build\ para Debug, build-release\ para Release)
rem ---------------------------------------------------------------------------
set "BUILD_DIR=build"
if /I "%CONFIG%"=="Release" set "BUILD_DIR=build-release"
echo [build] BUILD_DIR : %BUILD_DIR% ^(%CONFIG%^)
set "NEED_CONFIGURE=0"
if not exist "%BUILD_DIR%\build.ninja" set "NEED_CONFIGURE=1"
if not exist "%BUILD_DIR%\CMakeCache.txt" set "NEED_CONFIGURE=1"
if "%NEED_CONFIGURE%"=="1" goto :configure_decision
set "CACHED_TYPE="
for /f "tokens=2 delims==" %%T in ('findstr /B /C:"CMAKE_BUILD_TYPE:STRING=" "%BUILD_DIR%\CMakeCache.txt"') do set "CACHED_TYPE=%%T"
if /I not "%CACHED_TYPE%"=="%CONFIG%" set "NEED_CONFIGURE=1"
set "CACHED_CARGO_TARGET="
if exist "%BUILD_DIR%\.cargo_target_dir" set /p CACHED_CARGO_TARGET=<"%BUILD_DIR%\.cargo_target_dir"
if /I not "%CACHED_CARGO_TARGET%"=="%CARGO_TARGET_DIR%" set "NEED_CONFIGURE=1"

:configure_decision
if not "%NEED_CONFIGURE%"=="1" goto :build_step
echo [build] Configurando CMake ^(Ninja, %CONFIG%, %BUILD_DIR%^)...
"%CMAKE%" -S "%ROOT%" -B "%ROOT%\%BUILD_DIR%" -G Ninja -DCMAKE_BUILD_TYPE=%CONFIG% -DCMAKE_MAKE_PROGRAM="%NINJA%"
if errorlevel 1 goto :fail
if defined CARGO_TARGET_DIR (
  > "%BUILD_DIR%\.cargo_target_dir" <nul set /p="%CARGO_TARGET_DIR%"
) else (
  if exist "%BUILD_DIR%\.cargo_target_dir" del /q "%BUILD_DIR%\.cargo_target_dir"
)

rem ---------------------------------------------------------------------------
rem 4) Compilar
rem ---------------------------------------------------------------------------
:build_step
echo [build] Compilando yotei_vk ^(%CONFIG%, %BUILD_DIR%^)...
"%CMAKE%" --build "%ROOT%\%BUILD_DIR%" --config %CONFIG%
if errorlevel 1 goto :fail

rem ---------------------------------------------------------------------------
rem 5) Tests de Rust
rem ---------------------------------------------------------------------------
echo [build] Ejecutando cargo test --workspace...
"%CARGO%" test --workspace
if errorlevel 1 goto :fail

rem ---------------------------------------------------------------------------
rem 6) Smoke test opcional (--run)
rem ---------------------------------------------------------------------------
if not "%RUN_SMOKE%"=="1" goto :success
if not exist "%ROOT%\%BUILD_DIR%\yotei_vk.exe" goto :missing_exe
if not defined VK_LOADER_LAYERS_DISABLE set "VK_LOADER_LAYERS_DISABLE=VK_LAYER_RTSS"
echo [build] Ejecutando smoke test: %BUILD_DIR%\yotei_vk.exe (VK_LOADER_LAYERS_DISABLE=%VK_LOADER_LAYERS_DISABLE%)
"%ROOT%\%BUILD_DIR%\yotei_vk.exe"
if errorlevel 1 goto :fail
goto :success

:missing_exe
echo [ERROR] No existe %BUILD_DIR%\yotei_vk.exe tras la compilacion.
set "RC=1"
popd
exit /b %RC%

:success
echo [build] OK ^(%CONFIG%^)
popd
exit /b 0

:fail
set "RC=%ERRORLEVEL%"
if "%RC%"=="0" set "RC=1"
echo [build] FALLO ^(exit code %RC%^)
popd
exit /b %RC%
