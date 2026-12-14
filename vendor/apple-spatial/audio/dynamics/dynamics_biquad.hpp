#pragma once
#include "../../src/runtime_config.hpp"
#include "../assets_io/apple_asset.hpp"
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <optional>
#include <span>
#include <vector>
namespace MagicAapSpatial {
namespace AppleDynamicsDetail {
struct Biquad {
    float b0, b1, b2, a1, a2;
    float x1=0, x2=0, y1=0, y2=0;
    float Process(float x) {
        const float y=b0*x+b1*x1+b2*x2-a1*y1-a2*y2;
        x2=x1;x1=x;y2=y1;y1=y;return y;
    }
    void Reset(float value=0) {x1=x2=y1=y2=value;}
};
}

}
