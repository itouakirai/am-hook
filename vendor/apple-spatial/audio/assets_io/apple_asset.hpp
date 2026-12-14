#pragma once
#include <cstdint>
#include <filesystem>
#include <map>
#include <span>
#include <string>
#include <vector>
namespace MagicAapSpatial {
// Preparation-only readers. Original .ir and .aupreset files are kept intact.
struct PlistValue {
    double number = 0;
    std::string text;
    std::vector<std::uint8_t> data;
    std::vector<PlistValue> array;
    std::map<std::string, PlistValue> dictionary;
    const PlistValue& At(const std::string& key) const;
    double Number(const std::string& key, double fallback) const;
};
std::vector<std::uint8_t> ReadAsset(const std::filesystem::path& path);
PlistValue ReadBinaryPlist(std::span<const std::uint8_t> bytes);

}
