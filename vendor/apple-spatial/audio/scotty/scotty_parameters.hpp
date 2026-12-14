#pragma once
#include <array>
#include <filesystem>
namespace MagicAapSpatial {
struct ScottyParameters {
    std::array<float,34> value{};
    static ScottyParameters Load(const std::filesystem::path& file);
};

}
