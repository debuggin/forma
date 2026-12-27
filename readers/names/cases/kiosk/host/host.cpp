#include "till.h"

namespace kiosk {

Table submodule(std::span<const NamedFunction> functions) {
    Table module{};
    for (const NamedFunction& one : functions) {
        module.set(one.name, HostFunction{.call = one.function.call});
    }
    return module;
}

Results shelf_fill(Arguments&) { return {}; }
Results shelf_count(Arguments&) { return {}; }
Results door_lock(Arguments&) { return {}; }
Results lamp_dim(Arguments&) { return {}; }
Results clock_now(Arguments&) { return {}; }
Results radio_tune(Arguments&) { return {}; }
Results fan_spin(Arguments&) { return {}; }
Results sign_turn(Arguments&) { return {}; }
Results bell_ring(Arguments&) { return {}; }
Results own_assert(Arguments&) { return {}; }
Results platform_root(Arguments&) { return {}; }
Results process_run(Arguments&) { return {}; }
Results setting_get(Arguments&) { return {}; }
Results scale_weigh(Arguments&) { return {}; }

constexpr std::array kShelf{NamedFunction{"fill", {.call = &shelf_fill}}, NamedFunction{"count", {.call = &shelf_count}}};
constexpr NamedFunction kDoor[] = {{"lock", {.call = &door_lock}}};
constexpr NamedFunction kLamp[] = {{"dim", {.call = &lamp_dim}}};
constexpr NamedFunction kClock[] = {{"now", {.call = &clock_now}}};
constexpr NamedFunction kRadio[] = {{"tune", {.call = &radio_tune}}};
constexpr NamedFunction kFan[] = {{"spin", {.call = &fan_spin}}};
constexpr NamedFunction kSign[] = {{"turn", {.call = &sign_turn}}};
constexpr NamedFunction kBell[] = {{"ring", {.call = &bell_ring}}};
constexpr NamedFunction kPlatform[] = {{"root", {.call = &platform_root}}};
constexpr NamedFunction kProcess[] = {{"run", {.call = &process_run}}};

struct Scale {
    static Results weigh(Arguments&);
    static const ObjectType type;
};
Results Scale::weigh(Arguments&) { return {}; }
const ObjectType Scale::type = []() {
    static const NamedFunction methods[] = {{"weigh", {.call = &weigh}}};
    return ObjectType{.name = "scale", .methods = methods};
}();

void start(Engine& engine) {
    Table kiosk{};
    kiosk.set("shelf", submodule(kShelf));
    kiosk.set("door", submodule(kDoor));
    kiosk.set("lamp", submodule(kLamp));
    kiosk.set("clock", submodule(kClock));
    kiosk.set("radio", submodule(kRadio));
    kiosk.set("fan", submodule(kFan));
    kiosk.set("sign", submodule(kSign));
    kiosk.set("bell", submodule(kBell));
    kiosk.set("platform", submodule(kPlatform));
    kiosk.set("process", submodule(kProcess));
    Table globals{};
    globals.set("kiosk", kiosk);
    globals.set("assert", HostFunction{.call = &own_assert});
    engine.install(globals);
}

Table make_scene() {
    Table scene{};
    scene.set("weigh", HostFunction{.call = &scale_weigh});
    return scene;
}

const char* read_setting(const char* key) { return key; }
Table read_section(const char* key) { return {}; }

void settings() {
    read_setting("shop.hours.opens");
    read_setting("shop.hours.lunch");
    Table hours = read_section("shop.hours");
    hours.find_member("closes");
}

} // namespace kiosk
