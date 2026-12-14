#pragma once
#include "joc_math.hpp"
#include "joc_tables.hpp"

namespace MagicAapSpatial::AppleJoc {
inline constexpr unsigned MaxObjects=15, ParameterBands=23, MaxDownmixChannels=7;
inline constexpr unsigned FrameSlots=24, MaxUpdates=2;
// jocd_process_one_frame parser events passed to set_operating_state.
// Bounds failures are deliberately separate from these recoverable events.
enum class ParameterErrorCode {DownmixSelector=2,ObjectCount=3,UpdatePosition=5,TrailingData=6};
class ParameterError final:public std::runtime_error {
    ParameterErrorCode code_;
    unsigned clipGain_;
public:
    ParameterError(ParameterErrorCode code,const char* message,unsigned clipGain=128)
        :std::runtime_error(message),code_(code),clipGain_(clipGain){}
    ParameterErrorCode Code()const noexcept{return code_;}
    unsigned ClipGain()const noexcept{return clipGain_;}
};
class PayloadBits {
    std::span<const std::uint8_t> bytes_;
    std::size_t position_=0;
public:
    explicit PayloadBits(std::span<const std::uint8_t> bytes):bytes_(bytes){}
    unsigned Read(unsigned count) {
        if(count>32 || count>Remaining())throw std::runtime_error("Truncated JOC payload");
        unsigned value=0;
        while(count--) {value=(value<<1)|((bytes_[position_/8]>>(7-position_%8))&1);++position_;}
        return value;
    }
    std::size_t Remaining()const{return bytes_.size()*8-position_;}
    std::size_t Position()const{return position_;}
    void Align(){if(position_%8)Read(unsigned(8-position_%8));}
    int Symbol(std::span<const std::array<std::int32_t,2>> tree) {
        auto value=ReadHuffman(tree,[&]() -> std::optional<bool> {
            if(!Remaining())return {};return Read(1)!=0;
        });
        if(!value)throw std::runtime_error("Truncated JOC Huffman code");
        return *value;
    }
};
struct ObjectParameters {
    bool active=false,sparse=false,explicitPositions=false;
    unsigned bandIndex=0,quantMode=0,updateCount=0;
    std::array<unsigned,MaxUpdates> positions{};
    // [update][parameter band][downmix channel]; unused channels remain zero.
    std::array<std::array<float,ParameterBands*MaxDownmixChannels>,MaxUpdates> matrix{};
};
struct ParameterFrame {
    unsigned downmixIndex=0,downmixChannels=0,objectCount=0;
    // Preserve fields whose downstream meaning is still being traced.
    unsigned field3=0,field8=0,field10=0;
    std::array<ObjectParameters,MaxObjects> objects{};
    std::size_t consumedBits=0;
};

// Parameter-payload portion of AudioCodecs 0x3aa988. Input begins at its
// three-bit downmix selector, NOT at an E-AC-3 syncword or EMDF header.
// Stateless parsing is transactional: no prior-frame state changes on failure.
inline ParameterFrame DecodeParameterFrame(std::span<const std::uint8_t> payload) {
    PayloadBits bits(payload);ParameterFrame frame;
    frame.downmixIndex=bits.Read(3);frame.objectCount=bits.Read(6)+1;frame.field3=bits.Read(3);
    if(frame.downmixIndex>=Tables::DownmixChannels.size())throw ParameterError(ParameterErrorCode::DownmixSelector,"Invalid JOC downmix selector");
    if(frame.objectCount>MaxObjects)throw ParameterError(ParameterErrorCode::ObjectCount,"Invalid JOC object count");
    frame.downmixChannels=Tables::DownmixChannels[frame.downmixIndex];
    frame.field8=bits.Read(8);frame.field10=bits.Read(10);
    for(unsigned i=0;i<frame.objectCount;++i) {
        auto& object=frame.objects[i];object.active=bits.Read(1)!=0;
        if(!object.active)continue;
        object.bandIndex=bits.Read(3);object.sparse=bits.Read(1)!=0;object.quantMode=bits.Read(1);
        object.explicitPositions=bits.Read(1)!=0;object.updateCount=bits.Read(1)+1;
        if(object.explicitPositions)for(unsigned u=0;u<object.updateCount;++u) {
            object.positions[u]=bits.Read(5);
            if(object.positions[u]>=FrameSlots || (u && object.positions[u]<=object.positions[u-1]))
                throw ParameterError(ParameterErrorCode::UpdatePosition,"Invalid JOC update position",frame.field8);
        }
    }
    for(unsigned i=0;i<frame.objectCount;++i) {
        auto& object=frame.objects[i];if(!object.active)continue;
        const unsigned bands=Tables::FrequencyBands[object.bandIndex];
        const int modulus=Tables::QuantSteps[object.quantMode];
        using Tree=std::span<const std::array<std::int32_t,2>>;
        const Tree coefficients=object.sparse
            ?(object.quantMode?Tree(Tables::fine_coeff_sparse):Tree(Tables::coarse_coeff_sparse))
            :(object.quantMode?Tree(Tables::fine_generic):Tree(Tables::coarse_generic));
        for(unsigned u=0;u<object.updateCount;++u) {
            auto& matrix=object.matrix[u];std::array<unsigned,ParameterBands> positions{};
            if(object.sparse) {
                const Tree tree=frame.downmixChannels==5?Tree(Tables::pos5):Tree(Tables::pos7);
                positions[0]=bits.Read(3);
                for(unsigned b=1;b<bands;++b) {
                    unsigned value=positions[b-1]+bits.Symbol(tree);
                    if(value>=frame.downmixChannels)value-=frame.downmixChannels;
                    positions[b]=value;
                }
                for(unsigned b=0;b<bands;++b)if(positions[b]>=frame.downmixChannels)
                    throw std::runtime_error("Invalid sparse JOC channel");
            }
            const unsigned columns=object.sparse?1:frame.downmixChannels;
            for(unsigned c=0;c<columns;++c) {
                std::array<std::uint16_t,ParameterBands> quantized{};
                std::array<std::int16_t,ParameterBands> dequantized{};
                int previous=object.sparse?Tables::SparseSeeds[object.quantMode]:Tables::DenseSeeds[object.quantMode];
                for(unsigned b=0;b<bands;++b) {
                    int value=previous+bits.Symbol(coefficients);
                    if(value>=modulus)value-=modulus;
                    quantized[b]=std::uint16_t(value);previous=std::bit_cast<std::int16_t>(quantized[b]);
                }
                Dequantize(std::span(quantized).first(bands),std::span(dequantized).first(bands),object.quantMode);
                for(unsigned b=0;b<bands;++b)
                    matrix[b*MaxDownmixChannels+(object.sparse?positions[b]:c)]=float(dequantized[b])*(1.f/32768.f);
            }
            // Reverse traversal preserves source bands during in-place expansion.
            for(unsigned b=ParameterBands;b-->0;) {
                // Conversion table orders 23,15,...,1 bands, opposite the bitstream selector.
                const auto source=Tables::BandExpansion[(Tables::FrequencyBands.size()-1-object.bandIndex)*ParameterBands+b];
                for(unsigned c=0;c<frame.downmixChannels;++c)
                    matrix[b*MaxDownmixChannels+c]=matrix[source*MaxDownmixChannels+c];
            }
        }
    }
    bits.Align();frame.consumedBits=bits.Position();
    if(!frame.field3 && bits.Remaining())throw ParameterError(ParameterErrorCode::TrailingData,"Unexpected trailing JOC payload",frame.field8);
    return frame;
}
}
