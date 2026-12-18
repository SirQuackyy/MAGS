#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using Newtonsoft.Json.Linq;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal sealed partial class PreviewMeshSnap
    {
        // Capture the same axis conversion as PreviewHandleEdit. A global
        // step is a world unit. A local step is a parent-space unit.
        sealed class MoveBasis
        {
            public readonly Vector3 position;
            public readonly Matrix4x4 parent;
            public readonly Vector3[] directions = new Vector3[6];

            public MoveBasis(Transform root)
            {
                position = root.localPosition;
                parent = root.parent ? root.parent.localToWorldMatrix : Matrix4x4.identity;
                if (!float.IsFinite(parent.determinant) || parent.determinant <= 1e-9f) return;
                for (int i = 0; i < 3; i++)
                {
                    var unit = i == 0 ? Vector3.right : i == 1 ? Vector3.up : Vector3.forward;
                    directions[i] = PreviewHandles.LocalDirection(root, unit, false);
                    directions[i+3] = PreviewHandles.LocalDirection(root, unit, true);
                }
            }

            public bool Matches(MoveBasis other)
            {
                if (!position.Equals(other.position) || !parent.Equals(other.parent)) return false;
                for (int i = 0; i < directions.Length; i++)
                    if (!directions[i].Equals(other.directions[i])) return false;
                return true;
            }
        }

        MoveBasis move;
        Hit latestSource, latestDestination;

        public sealed class MoveCandidate
        {
            public readonly string Issue;
            public readonly float? Value;
            public readonly Vector3? LocalPosition;

            internal MoveCandidate(string issue) { Issue = issue; }
            internal MoveCandidate(float value, Vector3 position)
            {
                Issue = "";
                Value = value;
                LocalPosition = position;
            }
        }

        // One planner per Move. The axis and coordinate space
        // are fixed at begin. The client cannot supply either hit or a pose.
        public sealed class MovePlanner
        {
            readonly PreviewMeshSnap mesh;
            readonly int axis;
            readonly bool global;
            Hit source;
            long sourceSequence;

            public MovePlanner(PreviewMeshSnap mesh, int axis, bool global)
            {
                this.mesh = mesh;
                this.axis = axis;
                this.global = global;
            }

            public void Clear()
            {
                source = null;
                sourceSequence = 0;
            }

            // Always consume the prior source, including for a miss or a
            // legacy target query. Only a new verified vertex can replace it.
            public JObject Report(Hit hit, string kind, long sequence, bool requested) =>
                ReportCore(hit,kind,sequence,requested,false);

            public JObject Review(Hit hit, string kind, long sequence) =>
                ReportCore(hit,kind,sequence,true,true);

            JObject ReportCore(Hit hit, string kind, long sequence, bool requested, bool keepSource)
            {
                var from = source;
                var prior = sourceSequence;
                if (!keepSource) Clear();
                if (kind == "sourceVertex")
                {
                    if (!requested && sequence > 0 && mesh.Issue == "" && hit.Issue == "" &&
                        hit.Vertex >= 0 && ReferenceEquals(mesh.latestSource, hit))
                    {
                        source = hit;
                        sourceSequence = sequence;
                    }
                    return null;
                }
                if (!requested) return null;
                var receipt = new JObject { ["axis"] = axis, ["global"] = global };
                if (from != null) receipt["sourceSequence"] = prior;
                if (hit.Issue != "") receipt["issue"] = hit.Issue;
                else if (from == null) receipt["issue"] = "sourceRequired";
                else if (sequence <= prior || (kind != "surface" && kind != "targetVertex") ||
                    (kind == "targetVertex") != (hit.Vertex >= 0)) receipt["issue"] = "stale";
                else
                {
                    var move = mesh.PlanMove(from, hit, axis, global);
                    receipt["issue"] = move.Issue;
                    if (move.Issue == "")
                    {
                        var p = move.LocalPosition.Value;
                        receipt["position"] = new JArray(p.x, p.y, p.z);
                        receipt["value"] = move.Value.Value;
                    }
                }
                return receipt;
            }
        }

        // No Transform reads, raycasts, command, write, or Undo. This is only
        // a calculation on the last verified pair, never authority to apply it.
        public MoveCandidate PlanMove(Hit from, Hit to, int axis, bool global)
        {
            if (Issue != "" || move == null || from == null || to == null ||
                !ReferenceEquals(latestSource, from) || !ReferenceEquals(latestDestination, to))
                return new MoveCandidate("stale");
            if (axis < 0 || axis > 2) return new MoveCandidate("axis");
            var local = move.directions[axis + (global ? 3 : 0)];
            var world = move.parent.MultiplyVector(local);
            double Norm(double a, double b, double c) => a*a + b*b + c*c;
            double length = Norm(world.x, world.y, world.z);
            if (!Finite(local) || !Finite(world) || length < 1e-18) return new MoveCandidate("singular");

            double x = (double)to.Point.x - from.Point.x;
            double y = (double)to.Point.y - from.Point.y;
            double z = (double)to.Point.z - from.Point.z;
            double distance = Norm(x, y, z);
            if (!double.IsFinite(distance) || distance == 0) return new MoveCandidate("unchanged");
            // Require both <= 10 microunits and <= 0.001% of the move. A
            // closest point on an axis is not a valid substitute for the hit.
            double tolerance = Math.Min(1e-10, distance * 1e-10);
            double amount = (x*world.x + y*world.y + z*world.z) / length;
            if (Norm(x-amount*world.x, y-amount*world.y, z-amount*world.z) > tolerance)
                return new MoveCandidate("offAxis");

            // Mirror the float arithmetic and scalar range in Apply. Test the
            // actual rounded local position and world displacement, including
            // precision lost to a large parent translation.
            var start = move.position;
            double requested = start[axis] + amount;
            if (!double.IsFinite(requested) || Math.Abs(requested) > 100000)
                return new MoveCandidate("range");
            float value = (float)requested;
            var position = start + local * (value - start[axis]);
            var vector = move.parent.MultiplyVector(position - start);
            var translated = move.parent.MultiplyPoint3x4(position) - move.parent.MultiplyPoint3x4(start);
            bool Reaches(Vector3 delta) => Finite(delta) &&
                Norm(x-delta.x, y-delta.y, z-delta.z) <= tolerance &&
                (from.Point + delta - to.Point).sqrMagnitude <= tolerance;
            if (!Finite(position) || !Reaches(vector) || !Reaches(translated))
                return new MoveCandidate("precision");
            return new MoveCandidate(value, position);
        }
    }
}
#endif
