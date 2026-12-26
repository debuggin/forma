# Reads C++ by clang's own libraries. LLVM's published archive for Windows or Linux is all it needs:
#   cmake -G Ninja -B build -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=<the unpacked archive>
cmake_minimum_required(VERSION 3.28)
project(forma_cpp_reader LANGUAGES C CXX)

# The libraries are found by their names: the archive's own package files ask for libraries it does not have.
find_path(LLVM_FOLDER include/clang/AST/ASTContext.h REQUIRED)
file(GLOB libraries "${LLVM_FOLDER}/lib/${CMAKE_STATIC_LIBRARY_PREFIX}clang*${CMAKE_STATIC_LIBRARY_SUFFIX}"
    "${LLVM_FOLDER}/lib/${CMAKE_STATIC_LIBRARY_PREFIX}LLVM*${CMAKE_STATIC_LIBRARY_SUFFIX}"
    "${LLVM_FOLDER}/lib/${CMAKE_STATIC_LIBRARY_PREFIX}Polly*${CMAKE_STATIC_LIBRARY_SUFFIX}")
list(FILTER libraries EXCLUDE REGEX "/(lib)?(LLVM-C|clang[^/]*(Main|Remote|Plugin|_rt)[^/]*|clang)\\.(a|lib)$")
if(NOT libraries)
    message(FATAL_ERROR "no libraries of clang in ${LLVM_FOLDER}/lib")
endif()

add_executable(forma-cpp facts.cpp nolib.c)
target_compile_features(forma-cpp PRIVATE cxx_std_17)
target_include_directories(forma-cpp SYSTEM PRIVATE "${LLVM_FOLDER}/include")
target_compile_definitions(forma-cpp PRIVATE CLANG_BUILD_STATIC)
if(WIN32)
    set_property(TARGET forma-cpp PROPERTY MSVC_RUNTIME_LIBRARY MultiThreaded)
    target_compile_definitions(forma-cpp PRIVATE UNICODE _UNICODE _HAS_EXCEPTIONS=0)
    target_compile_options(forma-cpp PRIVATE $<$<COMPILE_LANGUAGE:CXX>:/GR- /EHs-c- /bigobj>)
    target_link_options(forma-cpp PRIVATE /STACK:67108864)
    target_link_libraries(forma-cpp PRIVATE ${libraries} psapi shell32 ole32 uuid advapi32 ws2_32 ntdll version)
else()
    target_compile_options(forma-cpp PRIVATE $<$<COMPILE_LANGUAGE:CXX>:-fno-rtti -fno-exceptions>)
    if(APPLE)
        target_link_libraries(forma-cpp PRIVATE ${libraries})
    else()
        target_link_libraries(forma-cpp PRIVATE -Wl,--start-group ${libraries} -Wl,--end-group pthread dl m rt)
    endif()
endif()
