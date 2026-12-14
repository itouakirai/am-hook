#pragma once
#include <array>
#include <cmath>
#include <numbers>
#include <stdexcept>

namespace MagicAapSpatial {
// Renderer Hamilton convention, XYZW. CoreMotion's Compose uses a different
// multiplication order; do not substitute it here. AudioDSP 0x4d6e88/0x4e2274.
using ListenerRotation=std::array<float,4>;
inline ListenerRotation NormalizeListener(ListenerRotation q) {
    double n=0;for(float v:q){if(!std::isfinite(v))throw std::invalid_argument("Nonfinite listener rotation");n+=double(v)*v;}
    if(n<1e-20)throw std::invalid_argument("Zero listener rotation");
    for(float& v:q)v=float(v/std::sqrt(n));return q;
}
inline ListenerRotation HamiltonListener(const ListenerRotation& a,const ListenerRotation& b) {
    return {a[3]*b[0]+a[0]*b[3]+a[1]*b[2]-a[2]*b[1],
            a[3]*b[1]-a[0]*b[2]+a[1]*b[3]+a[2]*b[0],
            a[3]*b[2]+a[0]*b[1]-a[1]*b[0]+a[2]*b[3],
            a[3]*b[3]-a[0]*b[0]-a[1]*b[1]-a[2]*b[2]};
}
// Explicit user recenter in renderer coordinates. This does not reset the
// motion estimator or replace Apple's automatic centering policy.
inline ListenerRotation RelativeListener(const ListenerRotation& reference,const ListenerRotation& current) {
    const auto q=NormalizeListener(reference);
    return NormalizeListener(HamiltonListener({-q[0],-q[1],-q[2],q[3]},current));
}
inline std::array<float,2> ListenerIrDirection(float az,float el,const ListenerRotation& listener) {
    constexpr float rad=std::numbers::pi_v<float>/180.f;
    const auto q=NormalizeListener(listener);
    const ListenerRotation inverse{-q[0],-q[1],-q[2],q[3]};
    const ListenerRotation v{std::cos(el*rad)*std::cos(az*rad),std::cos(el*rad)*std::sin(az*rad),-std::sin(el*rad),0};
    const auto rotated=HamiltonListener(HamiltonListener(inverse,v),q);
    return {std::atan2(rotated[1],rotated[0])/rad,
            std::atan2(-rotated[2],std::hypot(rotated[0],rotated[1]))/rad};
}
// Angle-based construction for test trajectories; live playback uses quaternions.
inline ListenerRotation ListenerRotationFromDegrees(float yaw,float pitch,float roll) {
    constexpr float half=std::numbers::pi_v<float>/360.f;
    return NormalizeListener(HamiltonListener(HamiltonListener(
        {0,0,std::sin(yaw*half),std::cos(yaw*half)},
        {0,std::sin(pitch*half),0,std::cos(pitch*half)}),
        {std::sin(roll*half),0,0,std::cos(roll*half)}));
}
}
