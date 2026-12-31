SELECT o.id, o.created_at, o.status, c.email, SUM(i.quantity * i.unit_price) AS total
FROM orders o
JOIN customers AS c ON c.id = o.customer_id
LEFT JOIN order_items i ON i.order_id = o.id
WHERE o.status IN ('paid', 'shipped')
  AND o.created_at BETWEEN :from_date AND :to_date
  AND c.country = 'IN'
GROUP BY o.id, o.created_at, o.status, c.email
HAVING SUM(i.quantity * i.unit_price) > 100
ORDER BY total DESC, o.created_at
LIMIT 50 OFFSET 100
