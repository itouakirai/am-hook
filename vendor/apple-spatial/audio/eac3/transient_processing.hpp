#pragma once
#include "transient_window.hpp"
#include <algorithm>
#include <bit>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
struct TransientState {
    std::int16_t active{},location{},length{},block{},pending{},elapsed{1536};
    std::array<float,1024> history{};
    unsigned writePosition{},readPosition{};
};
// tpnd_decode 0x394160. Called after overlap-add, before the output mixer.
// The location is the raw ten-bit syntax value; Apple scales it by four.
inline void ProcessTransient(unsigned block,bool syntax,bool present,unsigned location,unsigned length,
    TransientState& s,std::span<float,256> pcm) {
    if(block>=6 || location>1023 || length>255 || s.writePosition>=1024 || s.readPosition>=1024)
        throw std::invalid_argument("Invalid transient state or metadata");
    bool update=s.pending!=0;
    if(!update) {
        if(s.elapsed<1536)s.elapsed=std::int16_t(s.elapsed+256);
        if(syntax && present) {
            s.block=std::int16_t(int(block)-2);s.length=std::int16_t(length);s.location=std::int16_t(4*location);
            s.pending=((unsigned(s.location)-1024)&0xfffcu)<0x5fdu;
            update=int(s.elapsed)-(int(block)-1)*256+int(s.location)>=1536;
        }
    }
    std::int16_t nextPending=0;
    if(update) {
        nextPending=s.pending;
        if(s.pending==1) {
            const int next=(int(s.block)+1)*256;
            if(next>s.location) {s.elapsed=std::int16_t(next-s.location);s.active=0;nextPending=0;}
            else {s.active=next+256>std::int16_t((s.location&0xff00)-s.length-512);nextPending=1;}
            ++s.block;
        }
    }
    s.pending=nextPending;
    s.writePosition=(s.writePosition+256)%1024;
    std::copy(pcm.begin(),pcm.end(),s.history.begin()+s.writePosition);
    if(s.active!=1)return;
    const int start=(s.location&0xff00)-s.length-512;
    if(start/256==s.block) {
        int read=int(s.writePosition)-(s.location%256+256)-(s.length?0:256);
        if(read<0)read+=1024;
        if(read<0 || read>=1024)throw std::invalid_argument("Invalid transient history position");
        s.readPosition=unsigned(read);
    }
    const auto window=[](int i) {
        if(i<0 || i>=256)throw std::invalid_argument("Invalid transient window index");
        return std::bit_cast<float>(detail::TransientWindowBits[unsigned(i)]);
    };
    for(unsigned i=0;i<256;++i) {
        const int position=int(s.block)*256+int(i);
        if(position>=start && position<start+256) {
            const float current=pcm[i]*window(start+255-position);
            const float previous=s.history[s.readPosition]*window(position-start);
            pcm[i]=previous+current;
        } else if(position<s.location && position>=s.location-128) {
            const float current=pcm[i]*window(2*(position-s.location)+256);
            const float previous=s.history[s.readPosition]*window(2*(s.location-position-1));
            pcm[i]=previous+current;
        } else if(position>=start+256 && position<s.location-128)pcm[i]=s.history[s.readPosition];
        if(position>=start && position<s.location)s.readPosition=(s.readPosition+1)%1024;
    }
}
}
