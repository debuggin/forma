#pragma once
#include "table.h"

namespace kiosk {
namespace {
// Seen only by the file that includes this one.
Results till_open(Arguments&) { return {}; }
Results till_close(Arguments&) { return {}; }

constexpr NamedFunction method(std::string_view name, Results (*call)(Arguments&)) {
    return NamedFunction{.name = name, .function = HostFunction{.call = call}};
}
constexpr std::array<NamedFunction, 2> kTillMethods{{
    method("open", &till_open),
    method("close", &till_close),
}};
constexpr ObjectType kTill{.name = "till", .methods = kTillMethods};
} // namespace
} // namespace kiosk
