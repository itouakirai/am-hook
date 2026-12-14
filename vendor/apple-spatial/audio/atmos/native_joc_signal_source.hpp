#pragma once
#include "joc_signal_source.hpp"
#include "../eac3/native_pcm_decoder.hpp"
namespace MagicAapSpatial::AppleAtmos {
// Explicit native path. Shares packet timing, QMF/JOC reconstruction, OAM
// signal ordering and presentation discards with the existing player source.
// Construction requires explicit BED gain controls; no FFmpeg code is used.
using NativeJocSignalSource=DecodedJocSignalSource<NativeJocPcmDecoder>;
using RetainingNativeJocSignalSource=DecodedJocSignalSource<NativeJocPcmDecoder,true,true>;
using RecoveringNativeJocSignalSource=DecodedJocSignalSource<NativeJocPcmDecoder,true>;
}
