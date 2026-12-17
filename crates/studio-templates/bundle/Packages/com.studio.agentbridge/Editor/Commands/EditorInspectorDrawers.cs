using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    // Metadata only. Never construct a project drawer, attribute, Editor or
    // script object to decide if a field has specialist editing semantics.
    internal static class EditorInspectorDrawers
    {
        sealed class Registry
        {
            readonly HashSet<Type> exact=new HashSet<Type>();
            readonly HashSet<Type> children=new HashSet<Type>();
            readonly Dictionary<FieldInfo,bool> fields=new Dictionary<FieldInfo,bool>();

            internal Registry()
            {
                // DecoratorDrawer (headers, spacing etc.) does not own a value.
                foreach (var drawer in TypeCache.GetTypesWithAttribute<CustomPropertyDrawer>())
                {
                    if (drawer.IsAbstract || !typeof(PropertyDrawer).IsAssignableFrom(drawer)) continue;
                    foreach (var attribute in drawer.GetCustomAttributesData())
                    {
                        if (attribute.AttributeType!=typeof(CustomPropertyDrawer)) continue;
                        var args=attribute.ConstructorArguments;
                        if (args.Count==0 || !(args[0].Value is Type target)) continue;
                        // The typed writer already enforces Unity's built-in
                        // range and minimum. A project-specific drawer on an
                        // unrelated attribute remains in force on the same field.
                        if (target==typeof(MinAttribute) || target==typeof(RangeAttribute)) continue;
                        exact.Add(target);
                        if (args.Count>1 && args[1].Value is bool inherited && inherited)
                            children.Add(target);
                    }
                }
            }

            static bool Registered(HashSet<Type> types,Type type) =>
                types.Contains(type) || (type.IsGenericType && types.Contains(type.GetGenericTypeDefinition()));

            bool Matches(Type type)
            {
                if (Registered(exact,type)) return true;
                for (var parent=type.BaseType;parent!=null;parent=parent.BaseType)
                    if (Registered(children,parent)) return true;
                foreach (var contract in type.GetInterfaces())
                    if (Registered(children,contract)) return true;
                return false;
            }

            internal bool Owns(FieldInfo field)
            {
                if (fields.TryGetValue(field,out var result)) return result;
                result=Matches(field.FieldType);
                if (!result)
                    foreach (var attribute in field.GetCustomAttributesData())
                        if (typeof(PropertyAttribute).IsAssignableFrom(attribute.AttributeType) &&
                            Matches(attribute.AttributeType)) { result=true; break; }
                // Domain reload discards the whole index. Do not cache an
                // unbounded number of fields from a long editing session.
                if (fields.Count<4096) fields.Add(field,result);
                return result;
            }
        }

        static Registry registry;
        internal static bool Owns(SerializedProperty p)
        {
            var owner=p.serializedObject.targetObject;
            if (!(owner is MonoBehaviour) && !(owner is ScriptableObject)) return false;
            var type=owner.GetType();
            // The caller has already excluded array children, hidden fields,
            // deep paths and managed-reference traversal. A drawer on a parent
            // group owns the entire group, not just its top-level label.
            foreach (var name in p.propertyPath.Split('.'))
            {
                var field=EditorInspectorEdit.DeclaredField(type,name);
                if (field==null) return false;
                if ((registry??=new Registry()).Owns(field)) return true;
                type=field.FieldType;
            }
            return false;
        }
    }
}
