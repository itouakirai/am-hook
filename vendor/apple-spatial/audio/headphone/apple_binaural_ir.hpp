#pragma once
#include <array>
#include "../assets_io/apple_asset.hpp"
#include <cstdint>
#include <filesystem>
#include <map>
#include <span>
#include <string>
#include <vector>

namespace MagicAapSpatial {
class AppleBinauralIrDataset {
public:
    explicit AppleBinauralIrDataset(const std::filesystem::path& file);
    struct Evaluation {
        std::array<std::vector<float>,2> coefficients;
        // Effective separate directional delay; zero when baked into the asset.
        std::array<float,2> delays{};
    };
    // Retains separate coefficients/delays for the moving renderer. Allocates;
    // use on the rendering worker, not directly in a device callback.
    Evaluation EvaluateSeparate(float azimuth,float elevation) const;
    // Apple azimuth convention, exactly as recorded in the presets/dataset.
    // hrtfDelay selects the renderer's static 11-tap polyphase delay stage.
    // False returns interpolated coefficients without a separate delay stage.
    std::array<std::vector<float>, 2> Evaluate(float azimuth, float elevation, bool hrtfDelay=false) const;
    // Fully internalized direct path: modeling-delay compensation followed by
    // the same zero-directional-delay polyphase stage as the headphone output.
    std::vector<float> InternalizedFilter() const;
    std::size_t FilterLength() const { return length_; }
    std::size_t CoordinateCount() const { return records_.size(); }
    std::size_t ModelingDelay() const { return modelingDelay_; }
    float MaximumDirectionalDelay() const {
        float maximum=0;for(const auto& r:records_)for(float d:r.delays)if(d>maximum)maximum=d;
        return bakedDelay_?0:maximum;
    }
private:
    struct Record {
        float azimuth = 0, elevation = 0;
        std::array<float, 2> delays{};
        std::array<std::vector<float>, 2> coefficients;
    };
    std::size_t length_ = 0;
    std::size_t modelingDelay_ = 0;
    bool azimuthLinear_ = false, elevationLinear_ = false, bakedDelay_ = false;
    std::vector<Record> records_;
    struct Triangle {
        std::array<std::size_t,3> vertices;
        std::array<std::array<double,3>,3> inverse;
    };
    std::vector<Triangle> triangles_;
};
}
