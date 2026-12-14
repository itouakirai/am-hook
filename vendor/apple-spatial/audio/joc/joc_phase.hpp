#pragma once
#include "joc_math.hpp"
#include "joc_tables.hpp"
#include <algorithm>
#include <cmath>

namespace MagicAapSpatial::AppleJoc {
struct QmfComplex {float real=0,imag=0;};
using QmfSlot=std::array<QmfComplex,QmfBlockSamples>;
// AudioCodecs ph90_qmf_process 0x39bcac / ph90_rot_slot 0x39c2ec.
// The delay is present even with phase rotation disabled. Bin zero uses a
// separate 21-tap complex FIR when enabled; the remaining bins rotate -j.
class QmfPhase {
    static constexpr unsigned DelaySlots=10, HistorySlots=20, FilterTaps=21;
    std::array<QmfSlot,DelaySlots> delay_{};
    std::array<QmfComplex,HistorySlots> lowHistory_{};
    unsigned cursor_=0;
public:
    void Reset(){delay_={};lowHistory_={};cursor_=0;}
    void Process(std::span<QmfSlot> slots,bool enabled) {
        for(auto& slot:slots) {
            const auto low=slot[0];
            const auto input=slot;
            slot=delay_[cursor_];delay_[cursor_]=input;
            cursor_=(cursor_+1)%DelaySlots;
            if(enabled) {
                for(auto& bin:slot)bin={bin.imag,-bin.real};
                float real=0,imag=0;
                for(unsigned tap=0;tap<FilterTaps;++tap) {
                    const auto x=tap<HistorySlots?lowHistory_[tap]:low;
                    const float re=Tables::PhaseReal[tap],im=Tables::PhaseImag[tap];
                    real=std::fma(-x.imag,im,std::fma(x.real,re,real));
                    imag=std::fma(x.real,im,std::fma(x.imag,re,imag));
                }
                slot[0]={real+real,imag+imag};
            }
            std::move(lowHistory_.begin()+1,lowHistory_.end(),lowHistory_.begin());
            lowHistory_.back()=low;
        }
    }
};
}
