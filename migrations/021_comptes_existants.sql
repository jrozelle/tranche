-- Comptes d'avant la v50 : « a déjà visité Tranche » se lit dans les modifications envoyées depuis ses appareils
-- (device_id « nom · navigateur »). Sans cela, un membre qui ne s'est pas reconnecté passait pour « sans compte ».
UPDATE user SET last_login_at = (SELECT max(applied_at) FROM applied_op WHERE device_id LIKE user.name || ' · %')
 WHERE last_login_at IS NULL;
