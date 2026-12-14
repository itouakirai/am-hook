#pragma once
#include <array>
#include <bit>
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
// tsh_recordframe / tsh_estimatestreamtypeid, AudioCodecs 0x37BCA4/0x37BD9C.
// Each mask set contains an independent mask followed by eight dependent masks.
struct TimeSliceHistory {
    static constexpr unsigned ProgramCount=8;
    using Masks=std::array<std::uint8_t,ProgramCount+1>;
    enum Status : unsigned { Ok=0,Duplicate=8961,OutOfOrder=8962,
        MissingIndependent=8963,UnknownIdentity=8964,InvalidId=8965 };
    Masks previous{},current{};

    Status Record(unsigned type,unsigned id) noexcept {
        if(id>=ProgramCount)return InvalidId;
        const unsigned bit=1u<<id;
        if(type==0) {
            if(current[0]&bit)return Duplicate;
            if((unsigned(current[0])>>(id+1)) || (id && !(current[0]&1)))return OutOfOrder;
            current[0]|=std::uint8_t(bit);
            if(!(previous[0]&bit))previous.fill(0);
            return Ok;
        }
        if(type!=1)return UnknownIdentity;
        if(!current[0])return MissingIndependent;
        const unsigned program=std::bit_width(unsigned(current[0]))-1;
        auto& mask=current[program+1];
        if(mask&bit)return Duplicate;
        if(unsigned(mask)>>(id+1))return OutOfOrder;
        mask|=std::uint8_t(bit);
        return Ok;
    }

    // Preserve the caller's outputs if history cannot identify the frame.
    Status Estimate(std::uint16_t& type,std::uint16_t& id) const noexcept {
        if(!previous[0])return UnknownIdentity;
        if(previous==current){type=0;id=0;return Ok;}
        unsigned program=current[0]?std::bit_width(unsigned(current[0]))-1:0;
        for(;program<ProgramCount;++program) {
            const unsigned bit=1u<<program;
            if(!(previous[0]&bit))continue;
            if(!(current[0]&bit)){type=0;id=std::uint16_t(program);return Ok;}
            const unsigned missing=previous[program+1]&~unsigned(current[program+1]);
            if(missing){type=1;id=std::uint16_t(std::countr_zero(missing));return Ok;}
        }
        return UnknownIdentity;
    }
};
}
