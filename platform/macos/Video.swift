import Foundation
import VideoToolbox
import CoreGraphics

struct VideoStats: Decodable {
    var width,height,size,capture_us,encode_us,receive_us,seq:Int
    var hw,wgc:Bool
    var gpu_conversion,direct:Bool?
}

final class VideoDecoder {
    private var sps=Data(),pps=Data()
    private var session: VTDecompressionSession?
    private var format: CMVideoFormatDescription?
    private(set) var hardware=false
    deinit { if let session {VTDecompressionSessionInvalidate(session)} }
    static func nals(_ data:Data)->[Data] {
        data.withUnsafeBytes { bytes in
            let b=bytes.bindMemory(to:UInt8.self)
            var out=[Data](),start=0,zeros=0
            for i in b.indices {
                if b[i]==0 {zeros+=1;continue}
                if b[i]==1 && zeros>=2 {
                    if start>0 && start<i-zeros {out.append(Data(b[start..<(i-zeros)]))}
                    start=i+1
                    if out.count>2048 {return []}
                }
                zeros=0
            }
            if start>0 && start<b.count {out.append(Data(b[start...]))}
            return out
        }
    }
    private func configure(_ size:CGSize) throws {
        guard !sps.isEmpty,!pps.isEmpty else {throw LabError("缺少 H.264 参数")}
        var fmt:CMVideoFormatDescription?
        let status=sps.withUnsafeBytes{ (a:UnsafeRawBufferPointer) in
            pps.withUnsafeBytes{ (b:UnsafeRawBufferPointer) in
                CMVideoFormatDescriptionCreateFromH264ParameterSets(allocator:kCFAllocatorDefault,
                    parameterSetCount:2,parameterSetPointers:[a.bindMemory(to:UInt8.self).baseAddress!,b.bindMemory(to:UInt8.self).baseAddress!],
                    parameterSetSizes:[a.count,b.count],nalUnitHeaderLength:4,formatDescriptionOut:&fmt)
            }
        }
        guard status==noErr,let fmt else {throw LabError("无效视频格式")}
        let dim=CMVideoFormatDescriptionGetDimensions(fmt)
        guard dim.width==Int32(size.width),dim.height==Int32(size.height),max(dim.width,dim.height)<=1920,
              min(dim.width,dim.height)<=1080 else {throw LabError("视频尺寸已变化")}
        if let format,CMFormatDescriptionEqual(format,otherFormatDescription:fmt),session != nil {return}
        if let session {VTDecompressionSessionInvalidate(session)}
        session=nil; format=fmt
        let spec=[kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder:true] as CFDictionary
        let attrs=[kCVPixelBufferPixelFormatTypeKey:kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange] as CFDictionary
        guard VTDecompressionSessionCreate(allocator:kCFAllocatorDefault,formatDescription:fmt,decoderSpecification:spec,
            imageBufferAttributes:attrs,outputCallback:nil,decompressionSessionOut:&session)==noErr,let session else {throw LabError("视频解码器不可用")}
        _=VTSessionSetProperty(session,key:kVTDecompressionPropertyKey_RealTime,value:kCFBooleanTrue)
        var flag:CFTypeRef?
        _=withUnsafeMutablePointer(to:&flag){ ptr in
            VTSessionCopyProperty(session,key:kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,allocator:kCFAllocatorDefault,valueOut:ptr)
        }
        hardware=flag as? Bool ?? false
    }
    struct Picture { let image:CGImage; let sync:Bool; let packet:Data }
    // Each stored sync sample is independently seekable, including SPS and PPS.
    func decode(_ packet:Data,size:CGSize) throws -> Picture? {
        guard packet.count<=5*1024*1024 else {throw LabError("视频数据过大")}
        var avcc=Data(),key=false
        for nal in Self.nals(packet) {
            guard let first=nal.first else {continue}
            switch first&31 {
            case 7: sps=nal;continue
            case 8: pps=nal;continue
            case 5:key=true
            case 1:break
            default:continue
            }
            var len=UInt32(nal.count).bigEndian
            withUnsafeBytes(of:&len){avcc.append(contentsOf:$0)}
            avcc.append(nal)
        }
        if avcc.isEmpty {return nil}
        if key {try configure(size)}
        guard let session,let format else {return nil}
        var block:CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator:kCFAllocatorDefault,memoryBlock:nil,blockLength:avcc.count,blockAllocator:kCFAllocatorDefault,customBlockSource:nil,offsetToData:0,dataLength:avcc.count,flags:0,blockBufferOut:&block)==noErr,let block,
            avcc.withUnsafeBytes({ CMBlockBufferReplaceDataBytes(with:$0.baseAddress!,blockBuffer:block,offsetIntoDestination:0,dataLength:avcc.count) })==noErr else {throw LabError("无法读取视频帧")}
        var sample:CMSampleBuffer?
        guard CMSampleBufferCreateReady(allocator:kCFAllocatorDefault,dataBuffer:block,formatDescription:format,sampleCount:1,sampleTimingEntryCount:0,sampleTimingArray:nil,sampleSizeEntryCount:1,sampleSizeArray:[avcc.count],sampleBufferOut:&sample)==noErr,let sample else {throw LabError("视频采样失败")}
        final class Output { var pixel:CVPixelBuffer? }
        let output=Output()
        let rc=VTDecompressionSessionDecodeFrame(session,sampleBuffer:sample,flags:[],infoFlagsOut:nil){ status,_,buf,_,_ in
            if status==noErr {output.pixel=buf}
        }
        var image:CGImage?
        guard rc==noErr,let pixel=output.pixel,VTCreateCGImageFromCVPixelBuffer(pixel,options:nil,imageOut:&image)==noErr,let image else {throw LabError("解码失败 \(rc)")}
        let prefix=Data([0,0,0,1])
        return Picture(image:image,sync:key,packet:key ? prefix+sps+prefix+pps+packet : packet)
    }
}
