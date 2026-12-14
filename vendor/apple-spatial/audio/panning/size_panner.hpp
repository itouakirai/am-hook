#pragma once
#include "size_math.hpp"

namespace MagicAapSpatial::ApplePanner {
// Builds the native virtual-source grids for an explicitly supplied room.
// Zone selection and elevation-disabled rooms must be supplied by room setup.
class SizePanner {
    unsigned dimensions_,speakers_;
    std::array<std::vector<float>,3> grid_;
    std::array<std::vector<float>,5> boundary_;
    std::vector<float> Interpolate(unsigned axis,float coordinate,float size)const {
        const auto p=Interval(axis,coordinate),s=Interval(3,size);
        const auto w=GridWeights(p.fraction,s.fraction);
        const std::array<unsigned,4> indices{p.low*kSizeSteps+s.low,p.high*kSizeSteps+s.low,
                                           p.low*kSizeSteps+s.high,p.high*kSizeSteps+s.high};
        std::vector<float> out(speakers_);
        for(unsigned c=0;c<speakers_;++c) {
            out[c]=((w[0]*grid_[axis][indices[0]*speakers_+c]+w[1]*grid_[axis][indices[1]*speakers_+c])
                    +w[2]*grid_[axis][indices[2]*speakers_+c])+w[3]*grid_[axis][indices[3]*speakers_+c];
        }
        return out;
    }
    static void NormalizeEnergy(std::span<float> gains) {
        float energy=0;for(float v:gains)energy+=v*v;
        if(energy==0)return;
        const float scale=1.f/std::sqrt(energy);for(auto& v:gains)v*=scale;
    }
public:
    // Native zone layouts share the full room's ceiling virtual-source grids.
    // Floor grids and boundary factors are rebuilt for the restricted room.
    void ShareCeiling(const SizePanner& full,std::span<const unsigned> localToFull,
                      std::span<const Position> positions) {
        if(localToFull.size()!=speakers_ || positions.size()!=speakers_)
            throw std::invalid_argument("Invalid shared size-grid mapping");
        if(dimensions_!=3)return;
        for(unsigned c=0;c<speakers_;++c)if(positions[c][2]>=.5f) {
            if(localToFull[c]>=full.speakers_ || full.dimensions_!=3)
                throw std::invalid_argument("Missing shared ceiling speaker");
            for(unsigned axis=0;axis<3;++axis) {
                const unsigned cells=(axis==2?4:35)*kSizeSteps;
                for(unsigned cell=0;cell<cells;++cell)
                    grid_[axis][cell*speakers_+c]=full.grid_[axis][cell*full.speakers_+localToFull[c]];
            }
        }
    }
    explicit SizePanner(const PointPanner& point):dimensions_(point.Dimensions()),speakers_(point.Speakers()) {
        if(speakers_>34)throw std::invalid_argument("Native size panner supports at most 34 speakers");
        for(unsigned axis=0;axis<dimensions_;++axis) {
            const unsigned positions=axis==2?4:35,sources=axis==2?8:20;
            const float positionStep=axis==2?.33333334f:.029411765f;
            const float sourceStep=axis==2?.14285715f:.05263158f;
            std::vector<std::vector<float>> sourceGains;
            float source=0;
            for(unsigned n=0;n<sources;++n,source+=sourceStep)sourceGains.push_back(point.AxisGains(axis,source));
            auto& grid=grid_[axis];grid.resize(positions*kSizeSteps*speakers_);
            float position=0;
            for(unsigned p=0;p<positions;++p,position+=positionStep) {
                float size=0;
                for(unsigned s=0;s<kSizeSteps;++s,size+=kSizeStep) {
                    const float exponent=AdditionExponent(size);
                    source=0;
                    for(unsigned n=0;n<sources;++n,source+=sourceStep) {
                        const float weight=AxisWeight(axis,source,position,size);
                        for(unsigned c=0;c<speakers_;++c)
                            grid[(p*kSizeSteps+s)*speakers_+c]+=NativePow(weight*sourceGains[n][c],exponent);
                    }
                }
            }
        }
        boundary_[0]=point.AxisGains(0,0);boundary_[1]=point.AxisGains(0,1);
        boundary_[2]=point.AxisGains(1,0);boundary_[3]=point.AxisGains(1,1);
        boundary_[4]=point.AxisGains(2,1);
    }
    // Input point gains are blended only in the native small-size transition.
    void Apply(Position position,float objectSize,std::span<float> gains,bool sizeOnly=false)const {
        if(gains.size()!=speakers_)throw std::invalid_argument("Size panner gain count mismatch");
        for(float p:position)if(!std::isfinite(p) || p<0 || p>1)throw std::invalid_argument("Size position outside native room");
        const float size=ScaleSize(objectSize);
        if(size<kMinimumSize)return;
        const float exponent=AdditionExponent(size),inverse=1.f/exponent;
        const auto x=Interpolate(0,position[0],size);
        const auto y=dimensions_>=2?Interpolate(1,position[1],size):std::vector<float>(speakers_,1);
        const auto z=dimensions_==3?Interpolate(2,position[2],size):std::vector<float>(speakers_,1);
        std::vector<float> inside(speakers_),outside(speakers_),result(speakers_);
        for(unsigned c=0;c<speakers_;++c)inside[c]=(x[c]*y[c])*z[c];
        NormalizePseudo(inside);
        if(dimensions_>=2) {
            const float left=AxisWeight(0,0,position[0],size),right=AxisWeight(0,1,position[0],size);
            const float front=AxisWeight(1,0,position[1],size),back=AxisWeight(1,1,position[1],size);
            const float top=dimensions_==3?AxisWeight(2,1,position[2],size):0;
            for(unsigned c=0;c<speakers_;++c) {
                const float l=NativePow(left*boundary_[0][c],exponent)*(y[c]*z[c]);
                const float r=NativePow(right*boundary_[1][c],exponent)*(y[c]*z[c]);
                const float f=NativePow(front*boundary_[2][c],exponent)*(x[c]*z[c]);
                const float b=NativePow(back*boundary_[3][c],exponent)*(x[c]*z[c]);
                const float t=NativePow(top*boundary_[4][c],exponent)*(x[c]*y[c]);
                outside[c]=dimensions_==3?(((t+l)+r)+f)+b:((l+r)+f)+b;
            }
            NormalizePseudo(outside);
            const float fade=InsideFade(position,dimensions_,size);
            for(unsigned c=0;c<speakers_;++c) {
                const float value=((outside[c]+fade*inside[c])*.5f)*.0625f;
                result[c]=std::abs(value)<std::numeric_limits<float>::min()?0:NativePow(value,inverse);
            }
        } else for(unsigned c=0;c<speakers_;++c)
            result[c]=std::abs(inside[c])<std::numeric_limits<float>::min()?0:NativePow(inside[c],inverse);
        NormalizeEnergy(result);
        if(sizeOnly){std::copy(result.begin(),result.end(),gains.begin());return;}
        float pointWeight=0,sizeWeight=1;
        if(size<=.05f) {
            const float mix=((size*4.f)*.625f)*8.f;
            if(mix<=0){pointWeight=.5f;sizeWeight=0;}
            else if(mix<.9999695f) {
                const float angle=(mix*.3926991f)*4.f;
                pointWeight=std::cos(angle)*.5f;sizeWeight=std::sin(angle)*.5f;
            } else sizeWeight=.5f;
        }
        for(unsigned c=0;c<speakers_;++c)gains[c]=pointWeight*gains[c]+sizeWeight*result[c];
        NormalizeEnergy(gains);
    }
};
}
