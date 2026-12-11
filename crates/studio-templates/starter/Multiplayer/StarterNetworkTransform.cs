using Unity.Netcode.Components;
using UnityEngine;

namespace Game.Starter.Multiplayer
{
    /// <summary>
    /// NetworkTransform with an explicit authority switch (works the same on NGO 1.x, 2.x and 3.x).
    /// Owner-authoritative: the owning client moves its object and everyone follows — instant
    /// response, but the server trusts that client's position (fine for co-op, not for competitive
    /// games). Server-authoritative: the owner only sends input (see <see cref="NetworkPlayer"/>),
    /// the server moves the object.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class StarterNetworkTransform : NetworkTransform
    {
        [Tooltip("ON: the owning client moves this object (responsive, trusts the client). OFF: the server moves it from the owner's input.")]
        [SerializeField] bool ownerAuthoritative = true;

        public bool OwnerAuthoritative => ownerAuthoritative;

        protected override bool OnIsServerAuthoritative()
        {
            return !ownerAuthoritative;
        }
    }
}
