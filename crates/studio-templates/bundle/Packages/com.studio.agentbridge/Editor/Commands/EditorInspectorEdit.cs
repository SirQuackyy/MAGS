using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Called only by the main-thread editor_objects handler, after its project,
    // epoch, revision, selection, gesture and add-catalog checks.
    internal static class EditorInspectorEdit
    {
        const HideFlags Protected=HideFlags.NotEditable|HideFlags.HideInInspector|HideFlags.DontSaveInEditor;
        static bool applying;

        // Unity's native eye and picking locks are independent of serialized
        // hideFlags. Check each ancestor even when a lock was applied without
        // descendants. Neither a status read nor an edit changes visibility.
        internal static string HierarchyIssue(GameObject go)
        {
            if (!go || !go.scene.isLoaded || EditorUtility.IsPersistent(go))
                return "Select a loaded scene object.";
            // The public writer rejects preview and prefab stages separately.
            if (EditorSceneManager.IsPreviewScene(go.scene)) return "";
            const string unavailable="Check this object's visibility in Unity.";
            try
            {
                var visibility=SceneVisibilityManager.instance;
                if (visibility==null) return unavailable;
                int depth=0;
                for (var t=go.transform;t;t=t.parent)
                {
                    if (++depth>65) return "Edit this deep hierarchy in Unity.";
                    var node=t.gameObject;
                    if (((node.hideFlags|t.hideFlags)&(Protected|HideFlags.HideInHierarchy))!=0)
                        return "Unity protects this object or a parent.";
                    if (visibility.IsHidden(node)) return "Show this object and its parents in Unity to edit.";
                    if (visibility.IsPickingDisabled(node)) return "Enable picking for this object and its parents in Unity to edit.";
                }
                return "";
            }
            // A failed lock read must never enable a write or disconnect the
            // rest of the session, including the user's Scene preview.
            catch (Exception) { return unavailable; }
        }

        static string ObjectIssue(GameObject go)
        {
            if (!go || !go.scene.isLoaded || EditorUtility.IsPersistent(go) ||
                (go.hideFlags&Protected)!=0 || (go.transform.hideFlags&HideFlags.NotEditable)!=0 ||
                PrefabUtility.IsPartOfImmutablePrefab(go))
                return "Select an editable scene object.";
            if (EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                return "Wait for Unity to be idle in the main stage in Edit Mode.";
            return HierarchyIssue(go);
        }

        // Adding a RectTransform to an existing GameObject can replace its
        // Transform. The only supported prerequisite is a separate empty child.
        internal static JObject UiChildPreview(GameObject go)
        {
            if (ObjectIssue(go)!="" || go.transform is RectTransform ||
                PrefabUtility.IsPartOfPrefabInstance(go) || go.GetComponents<Component>().Any(c=>!c) ||
                go.transform.childCount>=2048 || go.name.Length==0 || go.name.Length>256 ||
                go.name.Any(char.IsControl) || (!EditorSceneManager.IsPreviewScene(go.scene) &&
                    (go.scene!=UnityEngine.SceneManagement.SceneManager.GetActiveScene() ||
                     string.IsNullOrEmpty(go.scene.path)))) return null;
            int depth=0;
            for (var parent=go.transform;parent;parent=parent.parent)
                if (++depth>64) return null;
            return new JObject {
                ["version"]=1, ["parent"]=EditorObjects.Id(go), ["parentName"]=go.name,
                ["scene"]=go.scene.path, ["layer"]=go.layer, ["count"]=go.transform.childCount,
                ["name"]=GameObjectUtility.GetUniqueNameForSibling(go.transform,"UI Element"),
                ["transform"]=EditorInspector.Signature(go,EditorInspector.Key(go.transform))
            };
        }

        internal static string ComponentIssue(Component c)
        {
            if (!c || c is Transform || (c.hideFlags&Protected)!=0 || EditorUtility.IsPersistent(c))
                return "Use the Transform controls or open this component in Unity.";
            return ObjectIssue(c.gameObject);
        }

        // Include inherited requirements. A RequireComponent can name up to
        // three dependencies. Never silently insert or tear down a second one.
        static IEnumerable<Type> Dependencies(Type type)
        {
            // Some built-in pairings are enforced in native code rather
            // than by a managed RequireComponent attribute.
            if (typeof(Joint).IsAssignableFrom(type)) yield return typeof(Rigidbody);
            if (typeof(Joint2D).IsAssignableFrom(type)) yield return typeof(Rigidbody2D);
            if (type==typeof(MeshRenderer)) yield return typeof(MeshFilter);
            foreach (RequireComponent attr in type.GetCustomAttributes(typeof(RequireComponent),true))
            {
                if (attr.m_Type0!=null) yield return attr.m_Type0;
                if (attr.m_Type1!=null) yield return attr.m_Type1;
                if (attr.m_Type2!=null) yield return attr.m_Type2;
            }
        }

        internal const string ParticlesRequired = "Add the paired particle system and renderer in Unity.";
        internal const string UrpRequired = "Add this component with its URP data in Unity.";
        internal static string AddIssue(GameObject go,Type type) => DescribeAddIssue(go,type,out _);

        internal static string DescribeAddIssue(GameObject go,Type type,out Type missing)
        {
            missing=null;
            var issue=ObjectIssue(go);
            if (issue!="") return issue;
            if (type==null || !type.IsSubclassOf(typeof(Component)) || type==typeof(Behaviour) ||
                type==typeof(MonoBehaviour) || type.IsAbstract || type.IsGenericType || type.ContainsGenericParameters ||
                typeof(Transform).IsAssignableFrom(type) || type.IsDefined(typeof(ObsoleteAttribute),true) ||
                type.GetCustomAttributes(typeof(AddComponentMenu),false).OfType<AddComponentMenu>()
                    .Any(a=>string.IsNullOrEmpty(a.componentMenu)))
                return "This component is not available in Add Component.";
            if (type==typeof(AudioBehaviour))
                return "Choose Audio Source or Audio Listener instead of their base class.";
            var parts=go.GetComponents<Component>();
            if (parts.Any(c=>!c)) return "Resolve missing scripts in Unity first.";
            for (var baseType=type;baseType!=null && baseType!=typeof(Component);baseType=baseType.BaseType)
                if (baseType.IsDefined(typeof(DisallowMultipleComponent),false) &&
                    parts.Any(c=>baseType.IsInstanceOfType(c)))
                    return "A component in this family is already attached.";
            if (typeof(Renderer).IsAssignableFrom(type) && parts.Any(c=>c is Renderer))
                return "A renderer is already attached.";
            if (parts.Any(c=>c.GetType()==type) && !typeof(MonoBehaviour).IsAssignableFrom(type) &&
                !typeof(Collider).IsAssignableFrom(type) && !typeof(Collider2D).IsAssignableFrom(type) &&
                type!=typeof(AudioSource))
                return "Already attached. Add another instance in Unity if supported.";
            if (type==typeof(ParticleSystem) || type==typeof(ParticleSystemRenderer))
                return ParticlesRequired;
            if ((type==typeof(Rigidbody) && parts.Any(c=>c is Rigidbody2D || c is CharacterController || c is ArticulationBody)) ||
                (type==typeof(Rigidbody2D) && parts.Any(c=>c is Rigidbody)) ||
                ((type==typeof(CharacterController) || type==typeof(ArticulationBody)) && parts.Any(c=>c is Rigidbody)))
                return "Resolve the conflicting physics components in Unity.";
#if STUDIO_HAS_URP
            if ((type==typeof(Camera) || type==typeof(Light)) &&
                UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline is UnityEngine.Rendering.Universal.UniversalRenderPipelineAsset)
                return UrpRequired;
#endif
            foreach (var required in Dependencies(type))
                if (!parts.Any(c=>required.IsInstanceOfType(c)))
                {
                    missing=required;
                    return $"Add {required.Name} first.";
                }
            return "";
        }

        internal static string RemoveIssue(Component c)
        {
            var issue=ComponentIssue(c);
            if (issue!="") return issue;
            if (PrefabUtility.IsPartOfPrefabInstance(c) && !PrefabUtility.IsAddedComponentOverride(c))
                return "Remove inherited prefab components in Unity.";
            if (c is ParticleSystem || c is ParticleSystemRenderer)
                return "Remove the paired particle system and renderer in Unity.";
            var parts=c.gameObject.GetComponents<Component>();
            if (parts.Any(p=>!p)) return "Resolve missing scripts in Unity first.";
#if STUDIO_HAS_URP
            if ((c is UnityEngine.Rendering.Universal.UniversalAdditionalLightData && parts.Any(p=>p is Light)) ||
                (c is UnityEngine.Rendering.Universal.UniversalAdditionalCameraData && parts.Any(p=>p is Camera)))
                return "The attached URP component needs this data.";
#endif
            foreach (var other in parts)
            {
                if (other==c) continue;
                foreach (var required in Dependencies(other.GetType()))
                    if (required.IsInstanceOfType(c) && !parts.Any(p=>p!=c && required.IsInstanceOfType(p)))
                        return $"Required by {other.GetType().Name}.";
            }
            return "";
        }

        internal static string ToggleIssue(Component c)
        {
            var issue=ComponentIssue(c);
            if (issue!="") return issue;
            int state=EditorUtility.GetObjectEnabled(c);
            return state==0 || state==1 ? "" : "This component has no enabled switch.";
        }

        static void Require(string issue)
        {
            if (issue!="") throw new CliException(issue);
        }

        static string Text(JObject args,string field,int limit)
        {
            var token=args?[field];
            if (token?.Type!=JTokenType.String || string.IsNullOrEmpty((string)token) ||
                ((string)token).Length>limit || ((string)token).Any(char.IsControl))
                throw new CliException($"Invalid Inspector {field}.");
            return (string)token;
        }

        static int Integer(JToken token)
        {
            if (token?.Type!=JTokenType.Integer || !int.TryParse(token.ToString(),NumberStyles.Integer,
                CultureInfo.InvariantCulture,out var value))
                throw new CliException("Enter a signed 32-bit integer.");
            return value;
        }

        static float Scalar(JToken token)
        {
            if (token?.Type!=JTokenType.Integer && token?.Type!=JTokenType.Float)
                throw new CliException("Enter a finite number.");
            double value=(double)token;
            if (!double.IsFinite(value) || !float.IsFinite((float)value) || (value!=0 && (float)value==0))
                throw new CliException("Number is outside the supported float range.");
            return (float)value;
        }

        static bool Flag(JToken token)
        {
            if (token?.Type!=JTokenType.Boolean) throw new CliException("Choose On or Off.");
            return (bool)token;
        }

        internal static FieldInfo DeclaredField(Type type,string name)
        {
            for (var t=type;t!=null;t=t.BaseType)
            {
                var field=t.GetField(name,BindingFlags.Instance|BindingFlags.DeclaredOnly|
                    BindingFlags.Public|BindingFlags.NonPublic);
                if (field!=null) return field;
            }
            return null;
        }

        // SerializedProperty bypasses the built-in Range and Min drawers.
        // Only resolve the value fields exposed by Visible (no arrays or
        // managed references). Never invoke a custom inspector to validate.
        internal static FieldInfo ScriptField(SerializedProperty p)
        {
            var owner=p.serializedObject.targetObject;
            if (!(owner is MonoBehaviour) && !(owner is ScriptableObject)) return null;
            var type=owner.GetType();
            FieldInfo field=null;
            foreach (var part in p.propertyPath.Split('.'))
            {
                field=DeclaredField(type,part);
                if (field==null) return null;
                type=field.FieldType;
            }
            return field;
        }

        internal static bool ScriptRotation(SerializedProperty p)
        {
            if (p.propertyType!=SerializedPropertyType.Quaternion || p.depth!=0 ||
                !(p.serializedObject.targetObject is MonoBehaviour) ||
                !EditorInspector.UnitRotation(p.quaternionValue)) return false;
            var field=ScriptField(p);
            return field?.FieldType==typeof(Quaternion) && !field.IsInitOnly &&
                !field.IsDefined(typeof(RangeAttribute),false) && !field.IsDefined(typeof(MinAttribute),false);
        }

        internal static bool ScriptHash(SerializedProperty p)
        {
            if (p.propertyType!=SerializedPropertyType.Hash128 || p.depth!=0 ||
                !(p.serializedObject.targetObject is MonoBehaviour)) return false;
            var field=ScriptField(p);
            return field?.FieldType==typeof(Hash128) && !field.IsInitOnly &&
                !field.IsDefined(typeof(RangeAttribute),false) && !field.IsDefined(typeof(MinAttribute),false);
        }

        static void CheckLimits(SerializedProperty p,double value)
        {
            var field=ScriptField(p);
            if (field==null) return;
            bool integer=p.propertyType==SerializedPropertyType.Integer;
            double Bound(float n) => integer ? Math.Truncate(n) : n;
            var min=field?.GetCustomAttribute<MinAttribute>();
            if (min!=null && !(value>=Bound(min.min)))
                throw new CliException($"Enter a value of at least {Bound(min.min)}.");
            var range=field?.GetCustomAttribute<RangeAttribute>();
            if (range==null) return;
            if (!integer && p.propertyType!=SerializedPropertyType.Float)
                throw new CliException("Open this range field in Unity.");
            if (!(value>=Bound(range.min) && value<=Bound(range.max)))
                throw new CliException($"Enter a value between {Bound(range.min)} and {Bound(range.max)}.");
        }

        // Extra numeric types use invariant text on the wire, including
        // UInt64 values that cannot pass through a floating-point JSON number.
        // Restrict new support to plain, directly declared or inherited script
        // fields. Native integer IDs and fields with drawers stay in Unity.
        internal static string ScriptNumberKind(SerializedProperty p)
        {
            if (p.depth!=0 || (p.propertyType!=SerializedPropertyType.Integer &&
                p.propertyType!=SerializedPropertyType.Float)) return null;
            var field=ScriptField(p);
            if (field==null || field.IsInitOnly || field.IsDefined(typeof(PropertyAttribute),true)) return null;
            var type=field.FieldType;
            switch (p.numericType)
            {
                case SerializedPropertyNumericType.Int8 when type==typeof(sbyte):
                case SerializedPropertyNumericType.UInt8 when type==typeof(byte):
                case SerializedPropertyNumericType.Int16 when type==typeof(short):
                case SerializedPropertyNumericType.UInt16 when type==typeof(ushort):
                case SerializedPropertyNumericType.UInt32 when type==typeof(uint):
                case SerializedPropertyNumericType.Int64 when type==typeof(long):
                case SerializedPropertyNumericType.UInt64 when type==typeof(ulong):
                case SerializedPropertyNumericType.Double when type==typeof(double) && double.IsFinite(p.doubleValue):
                    return p.numericType.ToString();
                default: return null;
            }
        }

        // Only independent, named bits of a directly serialized int-backed
        // [Flags] field are editable. A named combination only groups known
        // bits. Never treat aliases, undeclared bits or drawers as grants.
        internal static JObject ScriptFlagTable(SerializedProperty p)
        {
            if (p.depth!=0 || p.propertyType!=SerializedPropertyType.Enum ||
                !(p.serializedObject.targetObject is MonoBehaviour)) return null;
            var field=ScriptField(p);
            if (field==null || field.IsInitOnly || field.IsDefined(typeof(PropertyAttribute),true)) return null;
            var type=field.FieldType;
            if (!type.IsEnum || !type.IsDefined(typeof(FlagsAttribute),false) ||
                Enum.GetUnderlyingType(type)!=typeof(int) || type.IsDefined(typeof(ObsoleteAttribute),false) ||
                string.IsNullOrEmpty(type.AssemblyQualifiedName) || type.AssemblyQualifiedName.Length>512) return null;
            var members=type.GetFields(BindingFlags.Static|BindingFlags.Public);
            const int MaxGroups=12;
            if (members.Length>33+MaxGroups) return null;
            var slots=Enumerable.Repeat("",32).ToArray();
            var unique=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var groups=new SortedDictionary<uint,string>();
            string zero="";
            uint named=0;
            foreach (var item in members)
            {
                string name=item.Name;
                if (!item.IsLiteral || item.GetCustomAttributesData().Count!=0 ||
                    !(item.GetRawConstantValue() is int number) || name.Length==0 || name.Length>64 ||
                    name.Any(char.IsControl) || name!=name.Trim() || !unique.Add(name)) return null;
                uint mask=unchecked((uint)number);
                if (mask==0)
                {
                    if (zero!="") return null;
                    zero=name;
                    continue;
                }
                if ((mask&(mask-1))!=0)
                {
                    if (groups.Count>=MaxGroups || groups.ContainsKey(mask)) return null;
                    groups.Add(mask,name);
                    continue;
                }
                if ((mask&named)!=0) return null;
                named|=mask;
                for (int bit=0;bit<32;bit++) if (mask==(1u<<bit)) slots[bit]=name;
            }
            // A combination must decompose completely, including the sign bit.
            // A catch-all such as -1 cannot grant access to reserved positions.
            if (named==0 || groups.Keys.Any(mask=>(mask&~named)!=0)) return null;
            var table=new JObject { ["version"]=1, ["type"]=type.AssemblyQualifiedName,
                ["bits"]=p.intValue, ["slots"]=new JArray(slots) };
            if (groups.Count!=0)
            {
                // Older clients intentionally reject the richer table. Review
                // the exact sorted declarations, even if the bits are unchanged.
                table["version"]=2;
                table["zero"]=zero;
                table["groups"]=new JArray(groups.Select(g=>new JObject {
                    ["name"]=g.Value, ["bits"]=unchecked((int)g.Key) }));
            }
            return table;
        }

        static int ReviewedFlags(JObject info,JObject args)
        {
            if (!(info["flagEdit"] is JObject table) || (string)args["kind"]!="ScriptFlags" ||
                args["page"]?.Type!=JTokenType.Integer || args["propertyPage"]?.Type!=JTokenType.Integer ||
                args["layerTable"]!=null || args["previousMask"]!=null ||
                !JToken.DeepEquals(table,args["flagEdit"]))
                throw new CliException("Flag names or values changed. Reopen this field.");
            int value=Integer(args["value"]);
            int changes=value^(int)table["bits"];
            for (int bit=0;bit<32;bit++)
                if ((changes&(1<<bit))!=0 && (string)table["slots"][bit]=="")
                    throw new CliException("Only named flags can change. Other bits must be preserved.");
            return value;
        }

        static void AssignNumber(SerializedProperty p,string kind,JToken value)
        {
            if (ScriptNumberKind(p)!=kind || value?.Type!=JTokenType.String)
                throw new CliException("Refresh and edit a supported numeric script field.");
            var text=(string)value;
            if (text.Length==0 || text.Length>64 || text.Contains('\0') || text.Trim()!=text)
                throw new CliException("Enter a number of at most 64 characters.");
            var inv=CultureInfo.InvariantCulture;
            if (kind=="Double")
            {
                if (!double.TryParse(text,NumberStyles.Float,inv,out double n) || !double.IsFinite(n) ||
                    (n==0 && text.Split('e','E')[0].Any(c=>c>='1' && c<='9')))
                    throw new CliException("Enter a finite, representable double.");
                if (n==0 && text[0]=='-') n=BitConverter.Int64BitsToDouble(long.MinValue);
                p.doubleValue=n;
                if (BitConverter.DoubleToInt64Bits(p.doubleValue)!=BitConverter.DoubleToInt64Bits(n))
                    throw new CliException("Unity could not preserve this double.");
                return;
            }
            const NumberStyles sign=NumberStyles.AllowLeadingSign;
            switch (kind)
            {
                case "Int8" when sbyte.TryParse(text,sign,inv,out var i8): p.intValue=i8; break;
                case "UInt8" when byte.TryParse(text,sign,inv,out var u8): p.intValue=u8; break;
                case "Int16" when short.TryParse(text,sign,inv,out var i16): p.intValue=i16; break;
                case "UInt16" when ushort.TryParse(text,sign,inv,out var u16): p.intValue=u16; break;
                case "UInt32" when uint.TryParse(text,sign,inv,out var u32): p.uintValue=u32; break;
                case "Int64" when long.TryParse(text,sign,inv,out var i64): p.longValue=i64; break;
                case "UInt64" when ulong.TryParse(text,sign,inv,out var u64): p.ulongValue=u64; break;
                default: throw new CliException($"Enter a whole number in the {kind} range.");
            }
            // The desktop submits canonical integer text. Check native storage
            // before applying anything, including a clamped or truncated value.
            if ((string)EditorInspector.Property(p)["value"]!=text)
                throw new CliException("Unity could not preserve this integer.");
        }

        // Write one whole native value so Unity can record one Undo and
        // preserve its own serialization and prefab override semantics.
        static void AssignCoordinates(SerializedProperty p,string kind,JToken value)
        {
            int count=kind=="Vector2Int" ? 2 : kind=="Vector3Int" ? 3 :
                kind=="Rect" || kind=="RectInt" ? 4 : 6;
            if (p.propertyType.ToString()!=kind || !(value is JArray fields) || fields.Count!=count)
                throw new CliException($"Expected exactly {count} values for {kind}.");
            if (kind.EndsWith("Int",StringComparison.Ordinal))
            {
                var n=fields.Select(Integer).ToArray();
                CheckLimits(p,n.Min());
                if (count>=4)
                    for (int i=0;i<count/2;i++)
                    {
                        int size=n[i+count/2];
                        if (size<0 || (long)n[i]+size>int.MaxValue)
                            throw new CliException("Use non-negative sizes with ends in the signed 32-bit range.");
                    }
                if (kind=="Vector2Int") p.vector2IntValue=new Vector2Int(n[0],n[1]);
                else if (kind=="Vector3Int") p.vector3IntValue=new Vector3Int(n[0],n[1],n[2]);
                else if (kind=="RectInt") p.rectIntValue=new RectInt(n[0],n[1],n[2],n[3]);
                else p.boundsIntValue=new BoundsInt(n[0],n[1],n[2],n[3],n[4],n[5]);
                return;
            }
            var f=fields.Select(Scalar).ToArray();
            CheckLimits(p,f.Min());
            for (int i=0;i<count/2;i++)
            {
                float size=f[i+count/2], extent=count==6 ? size*.5f : size;
                if (size<0 || !float.IsFinite(f[i]+extent) ||
                    (count==6 && (!float.IsFinite(f[i]-extent) || extent*2f!=size)))
                    throw new CliException("Use non-negative sizes with finite, representable extents.");
            }
            if (kind=="Rect") p.rectValue=new Rect(f[0],f[1],f[2],f[3]);
            else p.boundsValue=new Bounds(new Vector3(f[0],f[1],f[2]),new Vector3(f[3],f[4],f[5]));
        }

        static void Assign(SerializedProperty p,string kind,JToken value)
        {
            switch (kind)
            {
                case "Int8": case "UInt8": case "Int16": case "UInt16":
                case "UInt32": case "Int64": case "UInt64": case "Double":
                    AssignNumber(p,kind,value);
                    break;
                case "Vector2Int": case "Vector3Int": case "Rect": case "RectInt":
                case "Bounds": case "BoundsInt":
                    AssignCoordinates(p,kind,value);
                    break;
                case "Quaternion":
                    if (!ScriptRotation(p) || !(value is JArray xyzw) || xyzw.Count!=4)
                        throw new CliException("Enter a script rotation with four components.");
                    var rotation=new Quaternion(Scalar(xyzw[0]),Scalar(xyzw[1]),Scalar(xyzw[2]),Scalar(xyzw[3]));
                    if (!EditorInspector.UnitRotation(rotation))
                        throw new CliException("Enter a unit quaternion. No normalization was applied.");
                    p.quaternionValue=rotation;
                    break;
                case "bool": p.boolValue=Flag(value); break;
                case "int":
                    int number=Integer(value);
                    CheckLimits(p,number);
                    p.intValue=number;
                    break;
                case "float":
                    float scalar=Scalar(value);
                    CheckLimits(p,scalar);
                    p.floatValue=scalar;
                    break;
                case "enum":
                    int index=Integer(value);
                    if (index<0 || index>=p.enumDisplayNames.Length)
                        throw new CliException("Choose a listed enum option.");
                    p.enumValueIndex=index;
                    break;
                case "hash128":
                    var hashText=value?.Type==JTokenType.String ? (string)value : null;
                    if (!ScriptHash(p) || hashText==null || hashText.Length!=32 ||
                        hashText.Any(ch=>!(ch>='0' && ch<='9') && !(ch>='a' && ch<='f') && !(ch>='A' && ch<='F')))
                        throw new CliException("Enter exactly 32 hexadecimal characters.");
                    var hash=Hash128.Parse(hashText);
                    if (!string.Equals(hash.ToString(),hashText,StringComparison.OrdinalIgnoreCase))
                        throw new CliException("Unity could not preserve this hash value.");
                    p.hash128Value=hash;
                    break;
                case "string":
                    if (value?.Type!=JTokenType.String || ((string)value).Length>256 || ((string)value).Contains('\0'))
                        throw new CliException("Enter text up to 256 characters without nulls.");
                    p.stringValue=(string)value;
                    break;
                case "vector2": case "vector3": case "vector4": case "color":
                    int size=kind=="vector2" ? 2 : kind=="vector3" ? 3 : 4;
                    if (!(value is JArray fields) || fields.Count!=size)
                        throw new CliException($"Expected exactly {size} values.");
                    var numbers=fields.Select(Scalar).ToArray();
                    if (kind!="color") CheckLimits(p,numbers.Min());
                    if (kind=="vector2") p.vector2Value=new Vector2(numbers[0],numbers[1]);
                    else if (kind=="vector3") p.vector3Value=new Vector3(numbers[0],numbers[1],numbers[2]);
                    else if (kind=="vector4") p.vector4Value=new Vector4(numbers[0],numbers[1],numbers[2],numbers[3]);
                    else p.colorValue=new Color(numbers[0],numbers[1],numbers[2],numbers[3]);
                    break;
                default: throw new CliException("Open this field in Unity.");
            }
        }

        static void RequireGroup(int group)
        {
            if (Undo.GetCurrentGroup()!=group)
                throw new CliException("Unity opened another Undo group. The Inspector change may have applied. Check Unity and refresh before editing again.");
        }

        static void Change(GameObject go,string label,Action write) => GroupChange(go,label,write,null);

        internal static void GroupChange(GameObject go,string label,Action write,Action readback,Action preflight=null)
        {
            if (applying) throw new CliException("Finish the current Inspector change first.");
            // A component callback can open an unrelated Undo group even on the
            // Editor thread. Never collapse across groups or roll back a newer one.
            var scene=go.scene;
            int? group=null;
            bool started=false;
            applying=true;
            try
            {
                Undo.IncrementCurrentGroup();
                group=Undo.GetCurrentGroup();
                // Opening a group can flush pending records and run project
                // callbacks. Revalidate before the first write. Never revert
                // someone else's records when that preflight aborts.
                preflight?.Invoke();
                RequireGroup(group.Value);
                Undo.SetCurrentGroupName(label);
                started=true;
                write();
                RequireGroup(group.Value);
                Undo.FlushUndoRecordObjects();
                RequireGroup(group.Value);
                readback?.Invoke();
                RequireGroup(group.Value);
                if (!go || go.scene!=scene || !scene.isLoaded)
                    throw new CliException("The target changed during the edit.");
                if (!scene.isDirty && !EditorSceneManager.IsPreviewScene(scene))
                    EditorSceneManager.MarkSceneDirty(scene);
                RequireGroup(group.Value);
            }
            catch
            {
                if (group.HasValue && started)
                {
                    RequireGroup(group.Value);
                    Undo.FlushUndoRecordObjects();
                    RequireGroup(group.Value);
                    Undo.RevertAllDownToGroup(group.Value);
                }
                throw;
            }
            finally
            {
                try
                {
                    if (group.HasValue && Undo.GetCurrentGroup()==group.Value)
                        Undo.IncrementCurrentGroup();
                }
                finally { applying=false; }
            }
        }

        // Json.NET compares floating-point tokens approximately. Even a very
        // small nonzero axis must not look like zero in a native readback.
        static bool SameValue(JToken left,JToken right)
        {
            if (!(left is JArray a)) return JToken.DeepEquals(left,right);
            return right is JArray b && a.Count==b.Count &&
                a.Select((v,i)=>(double)v==(double)b[i]).All(equal=>equal);
        }

        static void SetElement(Component c,JObject args,Action guard)
        {
            int index=EditorInspector.CheckElement(c,args);
            var go=c.gameObject;
            string key=(string)args["key"], parent=(string)args["elementEdit"]["parent"];
            string kind=(string)args["kind"];
            using var so=new SerializedObject(c);
            using var array=so.FindProperty(parent);
            if (array==null || index>=array.arraySize ||
                EditorInspector.ElementDigest(array,kind)!=(string)args["elementEdit"]["digest"])
                throw new CliException("Collection changed. Reopen this item.");
            var others=OtherFields(so,parent);
            using var item=array.GetArrayElementAtIndex(index);
            if (item==null || item.propertyPath!=(string)args["path"])
                throw new CliException("Collection index changed. Refresh Inspector.");
            string before=EditorInspector.ElementDigest(array,kind,index);
            Assign(item,kind,args["value"]);
            string expected=EditorInspector.ElementDigest(array,kind,index);
            if (before==null || expected==null || expected==before)
                throw new CliException("Enter a different supported value.");
            void Verify()
            {
                guard();
                if (!c || c.gameObject!=go || EditorInspector.CheckElement(c,args)!=index)
                    throw new CliException("The reviewed collection is stale.");
            }
            void Readback()
            {
                if (!c || c.gameObject!=go || EditorInspector.Key(c)!=key)
                    throw new CliException("Component changed during this edit.");
                using var current=new SerializedObject(c);
                using var values=current.FindProperty(parent);
                var rest=OtherFields(current,parent);
                if (EditorInspector.ElementDigest(values,kind,index)!=expected ||
                    others.Count!=rest.Count || others.Any(kv=>!rest.TryGetValue(kv.Key,out var v) || v!=kv.Value))
                    throw new CliException("Unity changed other fields. Review this item in Unity.");
            }
            GroupChange(go,"MAGS Edit "+parent+"["+index+"]",()=>
            {
                if (!so.ApplyModifiedProperties()) throw new CliException("Unity rejected the collection edit.");
                Readback();
            },Readback,Verify);
        }

        static void Set(Component c,JObject args,Action guard)
        {
            var path=Text(args,"path",512);
            using var so=new SerializedObject(c);
            so.Update();
            if (!EditorInspector.Visible(so,path))
                throw new CliException("Field is hidden or no longer available. Refresh Inspector.");
            using var p=so.FindProperty(path);
            if (p==null || p.propertyPath!=path || !p.editable || p.hasMultipleDifferentValues ||
                p.name=="m_Script" || p.name=="m_Enabled")
                throw new CliException("Field is not editable. Refresh Inspector.");
            var info=EditorInspector.Property(p);
            string kind=EditorInspector.EditKind(info);
            if (kind==null || (string)info["path"]!=path)
                throw new CliException("Field is read-only. Refresh Inspector.");
            if ((string)info["kind"]=="summary" && (args["kind"]?.Type!=JTokenType.String || (string)args["kind"]!=kind))
                throw new CliException("Field type changed. Refresh Inspector.");
            if ((kind=="hash128" || (string)args["kind"]=="hash128" || args["previousHash"]!=null) &&
                (kind!="hash128" || (string)args["kind"]!=kind || args["page"]==null ||
                    args["propertyPage"]==null || !JToken.DeepEquals(args["previousHash"],info["value"])))
                throw new CliException("Hash field changed. Refresh Inspector.");
            // Script rotations and ordinary four-float values must never be
            // interchangeable. Match the full reviewed quaternion, even its sign.
            if (kind=="Quaternion" || (string)args["kind"]=="Quaternion" || args["previousRotation"]!=null)
            {
                if (kind!="Quaternion" || args["page"]==null || args["propertyPage"]==null ||
                    !(args["previousRotation"] is JArray prior) || prior.Count!=4 ||
                    !SameValue(new JArray(prior.Select(Scalar)),info["displayValues"]))
                    throw new CliException("The reviewed rotation changed. Refresh Inspector.");
            }
            // A six-digit color keeps the reviewed alpha. Never reinterpret
            // RGBA as another four-number field. Protocol-1 callers without
            // previousColor still have to match the full component signature.
            bool color=kind=="color";
            if (color || (string)args["kind"]=="color" || args["previousColor"]!=null)
            {
                if (!color || (args["kind"]!=null && (string)args["kind"]!="color"))
                    throw new CliException("Color field type changed. Refresh Inspector.");
                if (args["previousColor"]!=null &&
                    ((string)args["kind"]!="color" || args["page"]==null || args["propertyPage"]==null ||
                     !(args["previousColor"] is JArray old) || old.Count!=4 ||
                     !SameValue(new JArray(old.Select(Scalar)),info["value"])))
                    throw new CliException("Color or alpha changed. Refresh Inspector.");
            }
            bool rendering=kind=="RenderingLayerMask";
            if (!rendering && (args["renderingReview"]!=null || (string)args["kind"]=="RenderingLayerMask"))
                throw new CliException("This field has no rendering layer mask. Refresh the component.");
            bool mask=kind=="LayerMask";
            if (!mask && args["physicsOverride"]!=null)
                throw new CliException("The field is not a physics mask. Refresh the component.");
            bool flags=kind=="ScriptFlags";
            if (!flags && (args["flagEdit"]!=null || (string)args["kind"]=="ScriptFlags"))
                throw new CliException("The field is not a supported script flag set. Refresh Inspector.");
            if (rendering)
            {
                uint requested=EditorInspectorLayers.ReviewedRendering(info,args);
                p.uintValue=requested;
                if (p.uintValue!=requested) throw new CliException("Unity could not preserve the rendering layer mask.");
            }
            else if (flags)
            {
                int requested=ReviewedFlags(info,args);
                p.intValue=requested;
                if (p.intValue!=requested) throw new CliException("Unity could not preserve the flag bits.");
            }
            else if (mask)
                EditorInspectorLayers.Assign(p,args,Integer(args["previousMask"]),Integer(args["value"]));
            else
            {
                if ((string)args["kind"]=="LayerMask" || args["layerTable"]!=null || args["previousMask"]!=null)
                    throw new CliException("The field is not a layer mask. Refresh the component.");
                Assign(p,kind,args["value"]);
            }
            if (kind=="Double" && (args["numberBits"]?.Type!=JTokenType.String ||
                (string)args["numberBits"]!=BitConverter.DoubleToInt64Bits(p.doubleValue).ToString("x16",CultureInfo.InvariantCulture)))
                throw new CliException("The entered double could not be verified. Refresh Inspector.");
            var expected=EditorInspector.EditValue(EditorInspector.Property(p));
            if (rendering && !JToken.DeepEquals(expected,args["value"]))
                throw new CliException("The requested rendering mask could not be verified.");
            if (info["coordinateEdit"]!=null || color)
            {
                var raw=(JArray)args["value"];
                var requested=kind.EndsWith("Int",StringComparison.Ordinal) ?
                    new JArray(raw.Select(Integer)) : new JArray(raw.Select(Scalar));
                if (!SameValue(requested,expected))
                    throw new CliException(color ?
                        "Unity cannot store these color channels exactly. Edit the field in Unity." :
                        "Unity could not represent the requested coordinates.");
            }
            if (expected==null || SameValue(EditorInspector.EditValue(info),expected))
                throw new CliException("Value is unchanged.");
            void Readback()
            {
                if (!c) throw new CliException("The edited component disappeared.");
                if (mask) EditorInspectorLayers.CheckTable(args);
                if (rendering) EditorInspectorLayers.ReviewedRendering(info,args);
                using var current=new SerializedObject(c);
                if (mask) EditorInspectorLayers.CheckPhysics(current,args,true);
                using var check=current.FindProperty(path);
                if (check==null || !SameValue(expected,EditorInspector.EditValue(EditorInspector.Property(check))))
                    throw new CliException("Unity changed the requested value. Check the field constraints.");
            }
            GroupChange(c.gameObject,"MAGS Edit "+p.displayName,()=>
            {
                // SerializedObject records Undo and prefab overrides itself.
                if (!so.ApplyModifiedProperties() || !c)
                    throw new CliException("Unity rejected the property change.");
                Readback();
            },Readback,()=>
            {
                guard();
                if (mask)
                {
                    EditorInspectorLayers.CheckTable(args);
                    if (args["physicsOverride"]!=null)
                    {
                        using var live=new SerializedObject(c);
                        EditorInspectorLayers.CheckPhysics(live,args,false);
                    }
                }
                if (rendering) EditorInspectorLayers.ReviewedRendering(info,args);
                if (flags && ReviewedFlags(info,args)!=(int)expected)
                    throw new CliException("Flag review changed. Reopen this field.");
            });
        }

        // A prefab merge can invoke validation callbacks. Require every
        // other visible property and its override state to survive unchanged.
        static Dictionary<string,(uint hash,bool overridden)> OtherFields(SerializedObject so,string except)
        {
            var fields=new Dictionary<string,(uint,bool)>(StringComparer.Ordinal);
            using var p=so.GetIterator();
            bool enter=true;
            while (p.NextVisible(enter))
            {
                enter=false;
                if (p.propertyPath!=except) fields.Add(p.propertyPath,(p.contentHash,p.prefabOverride));
            }
            return fields;
        }

        static void Revert(Component c,JObject args,Action guard)
        {
            var path=Text(args,"path",512);
            var proof=Text(args,"proof",64);
            using var so=new SerializedObject(c);
            so.Update();
            if (!EditorInspector.Visible(so,path))
                throw new CliException("The field is no longer visible. Refresh Inspector.");
            using var field=so.FindProperty(path);
            var preview=EditorInspector.RevertPreview(field);
            if (preview==null || field.propertyPath!=path || (string)preview["proof"]!=proof)
                throw new CliException("Prefab or instance changed. Refresh and review this override again.");
            // The proof authenticates the property pair. The additional
            // receipt confirms that this client actually reviewed both masks
            // against the exact Unity project layer table.
            var layers=preview["layerReview"] as JObject;
            void CheckReview()
            {
                if (layers==null)
                {
                    if (args["layerReview"]!=null) throw new CliException("This field has no layer comparison.");
                    return;
                }
                if (args["page"]?.Type!=JTokenType.Integer || args["propertyPage"]?.Type!=JTokenType.Integer ||
                    !JToken.DeepEquals(layers,args["layerReview"]) || args["physicsOverride"]!=null ||
                    args["renderingReview"]!=null || args["value"]!=null || args["flagEdit"]!=null ||
                    args["layerTable"]!=null || args["previousMask"]!=null)
                    throw new CliException("Review the prefab and instance layer masks again.");
            }
            CheckReview();
            var siblings=OtherFields(so,path);
            var go=c.gameObject;
            string key=EditorInspector.Key(c), slots=EditorInspector.Signature(go,"");
            void Readback()
            {
                if (!c || c.gameObject!=go || EditorInspector.Key(c)!=key || EditorInspector.Signature(go,"")!=slots)
                    throw new CliException("The component list changed while reverting.");
                if (layers!=null) EditorInspectorLayers.CheckTable(layers);
                using var updated=new SerializedObject(c);
                using var check=updated.FindProperty(path);
                if (check==null || check.prefabOverride ||
                    !SameValue(preview["value"],EditorInspector.EditValue(EditorInspector.Property(check))))
                    throw new CliException("Unity did not restore the reviewed prefab value.");
                var other=OtherFields(updated,path);
                if (siblings.Count!=other.Count || siblings.Any(pair=>!other.TryGetValue(pair.Key,out var now) ||
                    !now.Equals(pair.Value)))
                    throw new CliException("A second field changed. Review the override in Unity.");
            }
            GroupChange(go,"MAGS Revert "+field.displayName,()=>
            {
                // UserAction performs Unity's own override merge and records
                // a single Undo. No prefab asset is edited or saved here.
                PrefabUtility.RevertPropertyOverride(field,InteractionMode.UserAction);
                Readback();
            },Readback,()=>
            {
                guard();
                using var current=new SerializedObject(c);
                using var source=current.FindProperty(path);
                CheckReview();
                var latest=EditorInspector.RevertPreview(source);
                if (latest==null || (string)latest["proof"]!=proof)
                    throw new CliException("Prefab or instance changed. Refresh and review this override again.");
            });
        }

        internal static void Apply(GameObject go,JObject args) => ApplyGuarded(go,args,null);

        // Only Add returns a component. Preserve the exact instance from
        // Undo.AddComponent, even when several slots have the same type.
        internal static Component ApplyGuarded(GameObject go,JObject args,Action attached)
        {
            try
            {
                if (applying) throw new CliException("Finish the current Inspector change first.");
                if (args["fieldFind"] != null) throw new CliException("Field search is read only.");
                if (args["urpPair"]!=null || args["audioPair"]!=null || args["particlePair"]!=null || args["uiChild"]!=null)
                    throw new CliException("Open the separate structural review in Add Component.");
                Require(ObjectIssue(go));
                var op=Text(args,"op",16);
                if (op!="setElement" && (args["elementEdit"]!=null || args["elementIndex"]!=null))
                    throw new CliException("Collection review does not match this action.");
                if (op!="revert" && args["layerReview"]!=null)
                    throw new CliException("A prefab layer comparison can only revert its own override.");
                var key=op=="add" ? "" : Text(args,"key",1024);
                if (op=="add" && args["key"]!=null && (args["key"].Type!=JTokenType.String || (string)args["key"]!=""))
                    throw new CliException("Refresh the component list before adding.");
                var signature=Text(args,"signature",256);
                var scene=go.scene;
                void Verify()
                {
                    attached?.Invoke();
                    Require(ObjectIssue(go));
                    if (go.scene!=scene || signature!=EditorInspector.Signature(go,key))
                        throw new CliException("Components or fields changed. Refresh Inspector first.");
                }
                if (signature!=EditorInspector.Signature(go,key))
                    throw new CliException("Components or fields changed. Refresh Inspector first.");
                if (op=="add")
                {
                    string name=Text(args,"type",1024);
                    // Match an already loaded type. Never load an assembly from an input string.
                    var type=TypeCache.GetTypesDerivedFrom<Component>().SingleOrDefault(t=>t.AssemblyQualifiedName==name);
                    Require(AddIssue(go,type));
                    var before=go.GetComponents<Component>();
                    Component added=null;
                    void Added()
                    {
                        var after=go.GetComponents<Component>();
                        if (!added || added.GetType()!=type || after.Length!=before.Length+1 ||
                            before.Contains(added) || !after.Where(c=>c!=added).SequenceEqual(before))
                            throw new CliException("Unity could not add exactly this component. Use Unity to resolve dependencies.");
                    }
                    GroupChange(go,"MAGS Add "+type.Name,()=>
                    {
                        added=Undo.AddComponent(go,type);
                        Added();
                    },Added,Verify);
                    return added;
                }
                var c=EditorInspector.Resolve(go,key);
                Require(ComponentIssue(c));
                if (c.gameObject!=go || EditorInspector.Key(c)!=key)
                    throw new CliException("Selected component changed. Refresh Inspector.");
                // Reject mismatched pages before allocating an Undo group.
                // Recheck after Undo flush callbacks alongside the signature.
                string path=op=="set" || op=="revert" ? Text(args,"path",512) : "";
                if (op=="set" || op=="revert" || op=="toggle") EditorInspector.CheckEditPage(c,args,path);
                void VerifyPage()
                {
                    Verify();
                    EditorInspector.CheckEditPage(c,args,path);
                }
                switch (op)
                {
                    case "setElement": SetElement(c,args,Verify); return null;
                    case "set": Set(c,args,VerifyPage); return null;
                    case "revert": Revert(c,args,VerifyPage); return null;
                    case "toggle":
                        Require(ToggleIssue(c));
                        bool enabled=Flag(args["value"]);
                        if (EditorUtility.GetObjectEnabled(c)==(enabled ? 1 : 0))
                            throw new CliException("Enabled state is unchanged.");
                        void Toggled()
                        {
                            if (!c || c.gameObject!=go || EditorInspector.Key(c)!=key ||
                                EditorUtility.GetObjectEnabled(c)!=(enabled ? 1 : 0))
                                throw new CliException("Unity rejected the enabled state.");
                        }
                        GroupChange(go,"MAGS Toggle "+c.GetType().Name,()=>
                        {
                            Undo.RecordObject(c,"MAGS Toggle Component");
                            EditorUtility.SetObjectEnabled(c,enabled);
                            Toggled();
                            if (PrefabUtility.IsPartOfPrefabInstance(c))
                                PrefabUtility.RecordPrefabInstancePropertyModifications(c);
                        },Toggled,VerifyPage);
                        return null;
                    case "remove":
                        Require(RemoveIssue(c));
                        var remaining=go.GetComponents<Component>().Where(p=>p!=c).ToArray();
                        void Removed()
                        {
                            if (c || !go || !remaining.SequenceEqual(go.GetComponents<Component>()))
                                throw new CliException("Unity could not remove only this component.");
                        }
                        GroupChange(go,"MAGS Remove "+c.GetType().Name,()=>
                        {
                            Undo.DestroyObjectImmediate(c);
                            Removed();
                        },Removed,Verify);
                        return null;
                    default: throw new CliException("Unknown Inspector edit.");
                }
            }
            catch (CliException) { throw; }
            catch (Exception) { throw new CliException("Inspector edit failed. Check the component in Unity before trying again."); }
        }
    }
}
