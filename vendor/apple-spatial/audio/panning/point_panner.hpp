#pragma once
#include <array>
#include <cmath>
#include <span>
#include <stdexcept>
#include <utility>
#include <vector>

namespace MagicAapSpatial::ApplePanner {
using Position=std::array<float,3>;
using Row=std::vector<unsigned>;
using Layer=std::vector<Row>;
inline constexpr unsigned kMaximumPannerSpeakers=35;
// AudioCodecs 0x5f708c / 0x5f745c use this symmetric sin/cos evaluation.
inline std::array<float,2> Pair(float fraction) {
    constexpr float kQuarterPi=0.7853982f;
    const float value=fraction>0.5f?1.0f-fraction:fraction;
    const float angle=((value*kQuarterPi)*0.5f)*4.0f;
    const float s=std::sin(angle),c=std::cos(angle);
    return fraction>0.5f?std::array<float,2>{s,c}:std::array<float,2>{c,s};
}
class PointPanner {
public:
    // Positions and rows must come from the selected native speaker layout.
    // No assumed azimuth grid or substitute speaker layout is introduced here.
    PointPanner(std::vector<Position> speakers,Layer floor,Layer ceiling,unsigned dimensions)
        :speakers_(std::move(speakers)),floor_(std::move(floor)),ceiling_(std::move(ceiling)),dimensions_(dimensions) {
        if(speakers_.empty() || speakers_.size()>kMaximumPannerSpeakers || dimensions<1 || dimensions>3)
            throw std::invalid_argument("Invalid Apple point panner layout");
        Validate(floor_);if(dimensions==3)Validate(ceiling_);
    }
    std::vector<float> Gains(Position position,float floorY,float ceilingY)const {
        for(float value:position)if(!std::isfinite(value))throw std::invalid_argument("Nonfinite object position");
        if(!std::isfinite(floorY) || !std::isfinite(ceilingY))throw std::invalid_argument("Nonfinite layer position");
        auto gains=LayerGains(floor_,position[0],floorY);
        if(dimensions_!=3)return gains;
        const auto upper=LayerGains(ceiling_,position[0],ceilingY);
        std::array<float,2> weights;
        if(position[2]<=0)weights={1,0};
        else if(std::floor(position[2]*32768.0f)>=32767)weights={0,1};
        else weights=Pair(position[2]);
        for(unsigned i=0;i<gains.size();++i) {
            // Native multiply + multiply + add, rather than a fused sum.
            volatile float low=gains[i]*weights[0];
            volatile float high=upper[i]*weights[1];
            gains[i]=low+high;
        }
        return gains;
    }
    unsigned Dimensions()const{return dimensions_;}
    unsigned Speakers()const{return unsigned(speakers_.size());}
    // Native size_config_gains_along_* evaluates each separable coordinate.
    std::vector<float> AxisGains(unsigned axis,float coordinate)const {
        if(axis>2 || !std::isfinite(coordinate))throw std::invalid_argument("Invalid panner axis");
        if(axis==2) {
            std::array<float,2> pair;
            if(coordinate<=0)pair={1,0};
            else if(coordinate>=.9999695f)pair={0,1};
            else {const float angle=(coordinate*.3926991f)*4.f;pair={std::cos(angle),std::sin(angle)};}
            std::vector<float> gains(speakers_.size());
            for(unsigned i=0;i<gains.size();++i)gains[i]=pair[speakers_[i][2]<.5f?0:1];
            return gains;
        }
        auto gains=axis==0?Along(floor_,coordinate):Between(floor_,coordinate);
        if(dimensions_==3) {
            const auto upper=axis==0?Along(ceiling_,coordinate):Between(ceiling_,coordinate);
            for(unsigned i=0;i<gains.size();++i)gains[i]+=upper[i];
        }
        return gains;
    }
private:
    std::vector<Position> speakers_;Layer floor_,ceiling_;unsigned dimensions_;
    void Validate(const Layer& layer)const {
        if(layer.empty())throw std::invalid_argument("Empty panner layer");
        std::vector<bool> seen(speakers_.size());
        float previousY=-INFINITY;
        for(const auto& row:layer) {
            if(row.empty())throw std::invalid_argument("Empty panner row");
            float previousX=-INFINITY;float y=0;
            for(unsigned i=0;i<row.size();++i) {
                const unsigned index=row[i];
                if(index>=speakers_.size() || seen[index])throw std::invalid_argument("Invalid panner speaker index");
                seen[index]=true;const auto& p=speakers_[index];
                for(float value:p)if(!std::isfinite(value))throw std::invalid_argument("Nonfinite speaker coordinate");
                if(p[0]<=previousX)throw std::invalid_argument("Panner row must increase in x");
                if(i && p[1]!=y)throw std::invalid_argument("Inconsistent panner row y");
                previousX=p[0];y=p[1];
            }
            if(y<=previousY)throw std::invalid_argument("Panner rows must increase in y");
            previousY=y;
        }
    }
    std::vector<float> Along(const Layer& layer,float x)const {
        std::vector<float> along(speakers_.size());
        for(const auto& row:layer) {
            if(x<=speakers_[row.front()][0])along[row.front()]=1;
            else if(x>=speakers_[row.back()][0])along[row.back()]=1;
            else for(unsigned i=1;i<row.size();++i)if(x<=speakers_[row[i]][0]) {
                const float left=speakers_[row[i-1]][0],right=speakers_[row[i]][0];
                const auto pair=Pair((x-left)/(right-left));
                along[row[i-1]]=pair[0];along[row[i]]=pair[1];break;
            }
        }
        return along;
    }
    std::vector<float> Between(const Layer& layer,float y)const {
        std::vector<float> between(speakers_.size());
        const auto fill=[&](const Row& row,float gain){for(auto i:row)between[i]=gain;};
        if(y<=speakers_[layer.front().front()][1])fill(layer.front(),1);
        else if(y>speakers_[layer.back().front()][1])fill(layer.back(),1);
        else for(unsigned i=1;i<layer.size();++i)if(y<=speakers_[layer[i].front()][1]) {
            const float front=speakers_[layer[i-1].front()][1],back=speakers_[layer[i].front()][1];
            const auto pair=Pair((y-front)/(back-front));fill(layer[i-1],pair[0]);fill(layer[i],pair[1]);break;
        }
        return between;
    }
    std::vector<float> LayerGains(const Layer& layer,float x,float y)const {
        auto along=Along(layer,x);
        if(dimensions_<2)return along;
        const auto between=Between(layer,y);
        for(unsigned i=0;i<along.size();++i)along[i]*=between[i];
        return along;
    }
};
}
