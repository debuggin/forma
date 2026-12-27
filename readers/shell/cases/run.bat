@echo off
rem Behind `&rem -)` stands what a line calls, behind `&rem ~` what it only names, behind `&rem ?` what is not settled.
call :build one &rem -) :build
if not errorlevel 1 (call :BUILD two) else goto fail &rem -) :build &rem ~ :fail
for %%i in (a b) do call :build %%i &rem -) :build
call :%1 2>nul &rem ? :%1
call :bu%1 &rem ? :bu%1, :build
echo call :build
call :nowhere 2>nul &rem ? :nowhere
goto :eof
:: What it builds.
:build
echo build %1
call :twice &rem -) :twice
goto twice &rem ~ :twice
:twice
echo first
exit /b 0
:twice
echo second
exit /b 0
:fail  with text
goto :eof
