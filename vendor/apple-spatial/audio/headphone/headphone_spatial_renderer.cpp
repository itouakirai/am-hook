#include "headphone_spatial_renderer.hpp"
#include "apple_binaural_ir.hpp"
#include "apple_room_gains.hpp"
#include "apple_room_windows.hpp"
#include "apple_room_alignment.hpp"

namespace MagicAapSpatial {
namespace {
std::string Category(SpatialPreset p) {return p==SpatialPreset::Movie?"movie":"general";}
}
HeadphoneSpatialRenderer::HeadphoneSpatialRenderer(const std::filesystem::path& assets,SpatialPreset preset,HeadphoneDiagnosticBypass bypass,bool moving,std::span<const unsigned> channelLabels)
    :channelInput_(!channelLabels.empty()),labels_(channelLabels.begin(),channelLabels.end()),bypass_(bypass) {
    if(!channelInput_) {
        labels_={1,2,3,4,5,6};
        upmixer_=std::make_unique<ScottyUpmixer>(ScottyParameters::Load(assets/("aufx-scty-appl-headphone-"+Category(preset)+"-stereo.aupreset")),assets/"scotty-tables.bin");
        upmixer_->DiagnosticBypass(bypass.surroundDecorrelation,bypass.surroundShelf);
    }
    if(labels_.size()>MaxChannels)throw std::invalid_argument("Too many renderer input channels");
    for(std::size_t c=0;c<labels_.size();++c)
        if(std::find(labels_.begin(),labels_.begin()+c,labels_[c])!=labels_.begin()+c)
            throw std::invalid_argument("Duplicate renderer channel label");
    baseDirections_.resize(labels_.size());lastDirections_.resize(labels_.size());
    directGain_.resize(labels_.size());earlyGain_.resize(labels_.size());lateSend_.resize(labels_.size());
    const std::string name=preset==SpatialPreset::Movie?"Movie":"General";
    const AppleBinauralIrDataset hrir(assets/("HRIR_"+name+".ir"));
    const AppleBinauralIrDataset brir(assets/("BRIR_"+name+"_2026.ir"));
    const AppleBinauralIrDataset reverb(assets/("Reverb_"+name+"_2026.ir"));
    const auto presetBytes=ReadAsset(assets/("aumx-3dem-appl-headphone-"+Category(preset)+(channelInput_?"-multichannel.aupreset":"-stereo.aupreset")));
    const auto config=ReadBinaryPlist(presetBytes);
    const auto& inputs=config.At("InputProperties").array;
    const auto input=std::find_if(inputs.begin(),inputs.end(),[](const auto& v){return v.At("ElementNumber").number==0;});
    if(input==inputs.end())throw std::runtime_error("Missing spatial input element zero");
    const bool decorrelate=input->At("3214").number!=0&&!bypass.roomDecorrelation;
    for(std::size_t c=0;c<labels_.size();++c)lateDecorrelation_.emplace_back(0,c,decorrelate);
    const auto& globals=config.At("GlobalProperties").array.at(0);
    const float globalDrr=float(globals.At("3265").number);
    // 0x193B1C maps LFELowPassFrequency to property 3108.
    lfeLowpass_.assign(labels_.size(),Dsp::Biquad::LfeLowpass(float(globals.At("3108").number)));
    const auto roomWindows=AppleRoomWindows::Fallback(brir.FilterLength(),reverb.FilterLength());
    const auto alignment=AppleRoomAlignment::Headphone(hrir.ModelingDelay(),brir.ModelingDelay());
    directPadding_=alignment.directPadding;roomPadding_=alignment.roomPadding;
    if(moving) {
        movingHrir_=std::make_unique<AppleBinauralIrDataset>(hrir);movingBrir_=std::make_unique<AppleBinauralIrDataset>(brir);
        earlyWindow_.assign(brir.FilterLength(),1);roomWindows.Early(earlyWindow_);
    }
    auto late=reverb.Evaluate(0,0);
    for(auto& ear:late) {
        roomWindows.Late(ear);
        AppleRoomAlignment::Prepend(ear,alignment.roomPadding);
    }
    for(const auto& ear:late) {lateFilters_.emplace_back(ear);tail_=std::max(tail_,ear.size()-1);}
    filters_.reserve(2*labels_.size());
    for(std::size_t c=0;c<labels_.size();++c) {
        const auto channel=labels_[c];
        const bool lfe=channel==4 || channel==37;
        const auto& overrides=config.At("AUSMChannelOverrides").array;
        const auto it=std::find_if(overrides.begin(),overrides.end(),[&](const auto& v){return v.At("ChannelLabel").number==channel;});
        if(it==overrides.end()) throw std::runtime_error("Missing renderer channel override");
        const float az=float(it->At("Azimuth").number),el=float(it->At("Elevation").number),gain=float(it->At("Gain").number);
        auto direct=hrir.Evaluate(az,el,true);auto early=brir.Evaluate(az,el);
        if(lfe) {
            if(it->At("Distance").number!=0) throw std::runtime_error("Unsupported directional LFE preset");
            for(auto& ear:direct) ear=hrir.InternalizedFilter();
        }
        for(auto& ear:early) {
            roomWindows.Early(ear);
            AppleRoomAlignment::Prepend(ear,alignment.roomPadding);
        }
        for(auto& ear:direct) AppleRoomAlignment::Prepend(ear,alignment.directPadding);
        // Ordinary post-processing blend branch: parameter 35 defaults to 50%
        // (0x112568); 0x4E08FC keeps it at .5 under the global blend adjustment.
        // Supplied presets omit parameter 35. Internalization/BCM overrides,
        // Scene routing and host overrides remain outside this preset route.
        const auto roomGains=AppleRoomGains::FromDrr(globalDrr+float(it->At("DRRAdjustment").number));
        const float wet=roomGains.wet;
        lateSend_[c]=lfe||bypass.late?0.f:gain*wet;
        if(moving) {
            baseDirections_[c]=lastDirections_[c]={az,el};
            directGain_[c]=(bypass.direct?0.f:roomGains.dry)*gain*(lfe?3.1622777f:1.f);
            earlyGain_[c]=lfe||bypass.early?0.f:gain*wet;
            auto separated=hrir.EvaluateSeparate(az,el);
            for(int ear=0;ear<2;++ear) {
                auto taps=lfe?direct[ear]:std::move(separated.coefficients[ear]);
                if(!lfe)AppleRoomAlignment::Prepend(taps,alignment.directPadding);
                for(float& x:taps)x*=directGain_[c];
                filters_.emplace_back(taps);filters_.back().PrepareUpdates();
                for(float& x:early[ear])x*=earlyGain_[c];
                earlyFilters_.emplace_back(early[ear]);earlyFilters_.back().PrepareUpdates();
                directSpectrumSizes_.push_back(filters_.back().SpectrumSize());
                earlySpectrumSizes_.push_back(earlyFilters_.back().SpectrumSize());
                const auto capacity=std::size_t(std::ceil(hrir.MaximumDirectionalDelay()));
                directDelays_.emplace_back(capacity,8);
                directDelays_.back().SetTarget(lfe?0:separated.delays[ear]);
                // Ordinary direct path field324==0. Other native routing
                // configurations still need matching; this is explicit.
                directDelays_.back().SetSmoothing(.9996667504310608f);
                tail_=std::max({tail_,early[ear].size()-1,taps.size()+capacity+10});
            }
            continue;
        }
        for(int ear=0;ear<2;++ear) {
            const auto n=lfe?direct[ear].size():std::max(direct[ear].size(),early[ear].size());
            std::vector<float> taps(n);
            for(std::size_t i=0;i<n;++i) {
                const float dry=i<direct[ear].size()?direct[ear][i]:0.f;
                const float room=i<early[ear].size()?early[ear][i]:0.f;
                // AudioDSP 0x23BD28 marks LFE by channel label; 0x4E2274
                // applies +10 dB before the channel/renderer gains. This
                // compensates ScottyUpmixer's sqrt(.1) bass scale, not the master gain.
                const float rendererGain=lfe?3.1622777f:1.f;
                taps[i]=rendererGain*gain*((bypass.direct?0.f:roomGains.dry*dry)+(lfe||bypass.early?0.f:wet*room));
            }
            tail_=std::max(tail_,n-1);filters_.emplace_back(taps);
        }
    }
}
HeadphoneSpatialRenderer::PreparedRotation HeadphoneSpatialRenderer::PrepareRotation(ListenerRotation rotation)const {
    if(!movingHrir_)throw std::logic_error("Listener rotation requires prepared moving renderer");
    rotation=NormalizeListener(rotation);
    PreparedRotation update;update.direct.resize(2*labels_.size());update.early.resize(2*labels_.size());update.delays.resize(2*labels_.size());
    for(std::size_t c=0;c<labels_.size();++c){
        if(labels_[c]==4||labels_[c]==37)continue;
        const auto direction=ListenerIrDirection(baseDirections_[c][0],baseDirections_[c][1],rotation);
        auto direct=movingHrir_->EvaluateSeparate(direction[0],direction[1]);
        auto early=movingBrir_->Evaluate(direction[0],direction[1]);
        for(unsigned ear=0;ear<2;++ear){
            auto& taps=direct.coefficients[ear];AppleRoomAlignment::Prepend(taps,directPadding_);
            for(float& x:taps)x*=directGain_[c];
            for(std::size_t i=0;i<early[ear].size();++i)early[ear][i]*=earlyWindow_[i]*earlyGain_[c];
            AppleRoomAlignment::Prepend(early[ear],roomPadding_);
            const auto index=2*c+ear;
            update.direct[index]=Dsp::PartitionedConvolver::PrepareSpectrum(taps,directSpectrumSizes_[index]);
            update.early[index]=Dsp::PartitionedConvolver::PrepareSpectrum(early[ear],earlySpectrumSizes_[index]);
            update.delays[index]=direct.delays[ear];
        }
    }
    return update;
}
void HeadphoneSpatialRenderer::ApplyRotation(const PreparedRotation& update) {
    if(update.direct.size()!=filters_.size()||update.early.size()!=earlyFilters_.size()||update.delays.size()!=directDelays_.size())throw std::invalid_argument("Rotation layout mismatch");
    for(std::size_t i=0;i<filters_.size();++i){
        if(update.direct[i].empty())continue;
        filters_[i].QueueSpectrum(update.direct[i],128);earlyFilters_[i].QueueSpectrum(update.early[i],128);directDelays_[i].SetTarget(update.delays[i]);
    }
}
void HeadphoneSpatialRenderer::ExchangeRotation(PreparedRotation& update) {
    if(update.direct.size()!=filters_.size()||update.early.size()!=earlyFilters_.size()||update.delays.size()!=directDelays_.size())throw std::invalid_argument("Rotation layout mismatch");
    // Validate the whole update before exchanging any ownership.
    for(std::size_t i=0;i<filters_.size();++i)if(!update.direct[i].empty())
        if(update.direct[i].size()!=filters_[i].SpectrumSize()||update.early[i].size()!=earlyFilters_[i].SpectrumSize())throw std::invalid_argument("Rotation spectrum mismatch");
    for(std::size_t i=0;i<filters_.size();++i){
        if(update.direct[i].empty())continue;
        filters_[i].ExchangeSpectrum(update.direct[i],128);
        earlyFilters_[i].ExchangeSpectrum(update.early[i],128);
        directDelays_[i].SetTarget(update.delays[i]);
    }
}
void HeadphoneSpatialRenderer::SetListenerRotation(ListenerRotation rotation) {
    if(!movingHrir_)throw std::logic_error("Listener rotation requires prepared moving renderer");
    rotation=NormalizeListener(rotation);
    for(std::size_t c=0;c<labels_.size();++c) {
        if(labels_[c]==4 || labels_[c]==37)continue; // Internalized LFE must not follow the listener.
        const auto direction=ListenerIrDirection(baseDirections_[c][0],baseDirections_[c][1],rotation);
        if(!refreshDirections_&&std::abs(direction[0]-lastDirections_[c][0])<=.1f&&std::abs(direction[1]-lastDirections_[c][1])<=.1f)continue;
        auto direct=movingHrir_->EvaluateSeparate(direction[0],direction[1]);
        auto early=movingBrir_->Evaluate(direction[0],direction[1]);
        for(int ear=0;ear<2;++ear) {
            auto& taps=direct.coefficients[ear];
            AppleRoomAlignment::Prepend(taps,directPadding_);
            for(float& x:taps)x*=directGain_[c];
            for(std::size_t i=0;i<early[ear].size();++i)early[ear][i]*=earlyWindow_[i]*earlyGain_[c];
            AppleRoomAlignment::Prepend(early[ear],roomPadding_);
            filters_[2*c+ear].QueueTaps(taps,128);
            earlyFilters_[2*c+ear].QueueTaps(early[ear],128);
            directDelays_[2*c+ear].SetTarget(direct.delays[ear]);
        }
        lastDirections_[c]=direction;
    }
    refreshDirections_=false;
    // Early BRIRs currently follow the same listener rotation. Late diffuse
    // reverb remains in the existing Fixed route. Complete scene/post routing
    // and Apple's staggered early refresh are not claimed by this integration.
}
void HeadphoneSpatialRenderer::Reset() {if(upmixer_)upmixer_->Reset();for(auto& f:lfeLowpass_)f.Reset();for(auto& f:filters_)f.Reset();for(auto& f:earlyFilters_)f.Reset();for(auto& f:directDelays_)f.Reset();for(auto& f:lateFilters_)f.Reset();for(auto& f:lateDecorrelation_)f.Reset();for(auto& d:bypassDelay_)d.fill(0);bypassPosition_=0;refreshDirections_=true;}
void HeadphoneSpatialRenderer::Process(const float* left,const float* right,float* outLeft,float* outRight,std::size_t frames) {
    if(channelInput_)throw std::logic_error("Channel renderer requires planar input");
    ProcessInput(left,right,{},outLeft,outRight,frames);
}
void HeadphoneSpatialRenderer::ProcessChannels(std::span<const float* const> channels,float* outLeft,float* outRight,std::size_t frames) {
    if(!channelInput_ || channels.size()!=labels_.size())throw std::invalid_argument("Renderer channel count mismatch");
    for(auto* p:channels)if(!p && frames)throw std::invalid_argument("Null renderer input channel");
    ProcessInput(nullptr,nullptr,channels,outLeft,outRight,frames);
}
void HeadphoneSpatialRenderer::ProcessInput(const float* left,const float* right,std::span<const float* const> planes,float* outLeft,float* outRight,std::size_t frames) {
    for(std::size_t begin=0;begin<frames;begin+=8) {
      const auto count=std::min(std::size_t(8),frames-begin);
      std::array<std::array<float,8>,2*MaxChannels> direct{};
      std::array<float,8> directMix{};
      for(std::size_t j=0;j<count;++j) {
        const auto i=begin+j;
        for(unsigned stage=0;stage<3;++stage){const float target=(layerMask_&(1u<<stage))?1.f:0.f;
            layerGains_[stage]+=std::clamp(target-layerGains_[stage],-LayerRampStep,LayerRampStep);}
        directMix[j]=layerGains_[0];
        std::array<float,MaxChannels> channels{};
        if(channelInput_)for(std::size_t c=0;c<labels_.size();++c)channels[c]=planes[c][i];
        else {const auto upmixed=upmixer_->Process(left[i],right[i]);std::copy(upmixed.begin(),upmixed.end(),channels.begin());}
        float l=0,r=0,send=0;
        if(!channelInput_ && bypass_.upmixer) {
            channels={bypassDelay_[0][bypassPosition_],bypassDelay_[1][bypassPosition_],0,0,0,0};
            bypassDelay_[0][bypassPosition_]=left[i];bypassDelay_[1][bypassPosition_]=right[i];
            bypassPosition_=(bypassPosition_+1)%ScottyUpmixer::latency;
        }
        for(std::size_t c=0;c<labels_.size();++c)if(labels_[c]==4 || labels_[c]==37) {
            channels[c]=lfeLowpass_[c].Process(channels[c]);
            if(bypass_.lfe)channels[c]=0;
        }
        if(metering_)for(std::size_t c=0;c<labels_.size();++c)if(labels_[c]>=1&&labels_[c]<=6)
            channelPeaks_[labels_[c]-1]=std::max(channelPeaks_[labels_[c]-1],std::abs(channels[c]));
        // 0x4A59EC decorrelates each gained late send before summation.
        // 0x4A578C preserves a separate pre-decorrelation buffer for early IRs.
        for(std::size_t c=0;c<labels_.size();++c) {
            const float dl=filters_[2*c].Process(channels[c]),dr=filters_[2*c+1].Process(channels[c]);
            if(movingHrir_) {
                direct[2*c][j]=dl;direct[2*c+1][j]=dr;
                l+=earlyFilters_[2*c].Process(channels[c]);r+=earlyFilters_[2*c+1].Process(channels[c]);
            } else {l+=dl;r+=dr;}
            send+=lateDecorrelation_[c].Process(lateSend_[c]*channels[c]);
        }
        outLeft[i]=l*layerGains_[1]+lateFilters_[0].Process(send)*layerGains_[2];outRight[i]=r*layerGains_[1]+lateFilters_[1].Process(send)*layerGains_[2];
      }
      if(movingHrir_)for(std::size_t k=0;k<2*labels_.size();++k) {
          auto block=std::span(direct[k]).first(count);
          if(labels_[k/2]!=4 && labels_[k/2]!=37)directDelays_[k].Process(block,block);
          auto* out=k%2?outRight:outLeft;
          for(std::size_t j=0;j<count;++j)out[begin+j]+=direct[k][j]*directMix[j];
      }
    }
}
}
