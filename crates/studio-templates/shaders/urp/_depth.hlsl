Pass
{
    Name "DepthOnly"
    Tags { "LightMode" = "DepthOnly" }
    ZWrite On
    ColorMask R

    HLSLPROGRAM
    #pragma vertex DepthVert
    #pragma fragment DepthFrag
    #pragma multi_compile_instancing

    struct DepthAttributes
    {
        float4 positionOS : POSITION;
        float2 uv : TEXCOORD0;
        UNITY_VERTEX_INPUT_INSTANCE_ID
    };

    struct DepthVaryings
    {
        float4 positionCS : SV_POSITION;
        float2 uv : TEXCOORD0;
        UNITY_VERTEX_INPUT_INSTANCE_ID
        UNITY_VERTEX_OUTPUT_STEREO
    };

    DepthVaryings DepthVert(DepthAttributes input)
    {
        DepthVaryings output = (DepthVaryings)0;
        UNITY_SETUP_INSTANCE_ID(input);
        UNITY_TRANSFER_INSTANCE_ID(input, output);
        UNITY_INITIALIZE_VERTEX_OUTPUT_STEREO(output);
        output.positionCS = TransformObjectToHClip(input.positionOS.xyz);
        output.uv = TRANSFORM_TEX(input.uv, _BaseMap);
        return output;
    }

    half4 DepthFrag(DepthVaryings input) : SV_Target
    {
        UNITY_SETUP_INSTANCE_ID(input);
        UNITY_SETUP_STEREO_EYE_INDEX_POST_VERTEX(input);
        StudioClip(input.uv);
        return half4(input.positionCS.z, 0, 0, 0);
    }
    ENDHLSL
}
