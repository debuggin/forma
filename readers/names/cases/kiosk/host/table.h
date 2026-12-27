#pragma once
#include <array>
#include <span>
#include <string_view>

struct Results {};
struct Arguments {};
struct HostFunction {
    Results (*call)(Arguments&) = nullptr;
};
struct NamedFunction {
    std::string_view name;
    HostFunction function;
};
struct ObjectType {
    std::string_view name;
    std::span<const NamedFunction> methods;
};
struct Table {
    void set(std::string_view key, HostFunction value);
    void set(std::string_view key, Table value);
};
struct Engine {
    void install(Table globals);
};
Table submodule(std::span<const NamedFunction> functions);
const char* read_setting(const char*);
Table read_section(const char*);
